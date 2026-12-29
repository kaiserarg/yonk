//! A Java class, interface or record whose type parameter one side bounds, or
//! whose bound it narrows, and a use with a type argument outside the bound that
//! the other side adds (bead yonk-1lp83.324). `check_generics_java.rs` has the
//! number of type parameters.
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the type
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    uses: String,
}

const K: &str = "package p;\n\nclass K<T> {\n}\n";
const USE: &str = "package p;\n\nclass U {\n    K<String> k;\n}\n";

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// A file only the side that changes the type changes.
fn edits(path: &'static str, base: &str, from: &str, to: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: replaced(base, from, to),
        uses: base.into(),
    }
}

/// A file the side that adds the use changes from `base` to `text`.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    File {
        path,
        base: base.into(),
        changes: base.into(),
        uses: text.into(),
    }
}

/// A file that side adds.
fn new(path: &'static str, text: &str) -> File {
    uses(path, "", text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    uses(path, text, text)
}

/// `K<T>` becomes `K<T extends bound>`.
fn bounded(bound: &str) -> File {
    edits("p/K.java", K, "K<T>", &format!("K<T extends {bound}>"))
}

/// `K` bounded by `Number`, and a new `U` with `member` as line 4.
fn member(member: &str) -> Vec<File> {
    by("Number", member)
}

/// `K` bounded by `bound`, and a new `U` with `member` as line 4.
fn by(bound: &str, member: &str) -> Vec<File> {
    vec![bounded(bound), new("p/U.java", &with(member))]
}

/// `U` with `member` as line 4.
fn with(member: &str) -> String {
    replaced(USE, "K<String> k;", member)
}

/// The types `text` declares, in a file neither side changes.
fn types(text: &str) -> File {
    same("p/A.java", &format!("package p;\n\n{text}\n"))
}

/// `files` and `more`.
fn and(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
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
    let text = merge(&f.changes, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.changes), "{name}");
    text
}

/// The texts of ours and theirs when `side` changes the type.
fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.changes, &f.uses),
        MergeSide::Theirs => (&f.uses, &f.changes),
    }
}

/// Every finding, of any kind, when `side` changes the type.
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
    check_merge(&versions)
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// What one finding says: the bounded parameter and its bounds, and what the
/// other side added.
type Want<'a> = (&'a str, &'a str);

fn finding((bounded, added): Want, path: Option<&str>, side: MergeSide) -> Finding {
    let (_, c, a) = SIDES[usize::from(side == MergeSide::Theirs)];
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "K".into(),
        side: Some(side),
        message: format!("{c} bounded type parameter {bounded}, but {a} added {added}"),
    }
}

/// Check git's merged text in both side orders: exactly these findings, all in
/// `p/U.java`.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.uses, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want.iter().map(|w| finding(*w, Some("p/U.java"), side)).collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} bounded the type)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const BY_NUMBER: &str = "`T` of `K` by `Number`";
const STRING: &str = "a use with type argument `String` at line 4";

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_cases_are_reported() {
    let u = "package p;\n\nclass U {\n}\n";
    let bound = "package p;\n\nclass U {\n    K<String> k = new K<>();\n}\n";
    let bound_new = "package p;\n\nclass U {\n    void g() {\n        System.out.println(new K<String>());\n    }\n}\n";
    for (name, used, line) in [("java-bound", bound, 4), ("java-bound-new", bound_new, 5)] {
        let files = [bounded("Number"), uses("p/U.java", u, used)];
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for (side, changes, adds) in SIDES {
            let want = Finding {
                path: Some("p/U.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: "K".into(),
                side: Some(side),
                message: format!(
                    "{changes} bounded type parameter `T` of `K` by `Number`, but {adds} added a use with type argument `String` at line {line}"
                ),
            };
            assert_eq!(findings(&files, &merged, side), [want], "{name}");
        }
    }
}

#[test]
fn a_refused_argument_is_reported() {
    let k = |from: &str, to: &str| {
        edits("p/K.java", &replaced(K, "<T>", from), from, to)
    };
    let u = |text: &str| new("p/U.java", &with(text));
    let one = |arg: &str| format!("a use with type argument `{arg}` at line 4");
    let (a, long) = (one("A"), one("Long"));
    let plain = "class A {\n}";
    let own = "interface I {\n}\n\nclass A {\n}";
    for (name, files, want) in [
        (
            "narrowed from CharSequence",
            vec![
                k("<T extends CharSequence>", "<T extends Number>"),
                u("K<String> k;"),
            ],
            (BY_NUMBER, STRING),
        ),
        (
            "narrowed from Number",
            vec![
                k("<T extends Number>", "<T extends Integer>"),
                u("K<Long> k;"),
            ],
            ("`T` of `K` by `Integer`", &*long),
        ),
        (
            "the second parameter",
            vec![k("<S, T>", "<S, T extends Number>"), u("K<String, String> k;")],
            (BY_NUMBER, STRING),
        ),
        (
            "one bound of two",
            and(by("Number  &  I", "K<Long> k;"), types(own)),
            ("`T` of `K` by `Number & I`", &long),
        ),
        (
            "own class, own interface",
            and(by("I", "K<A> k;"), types(own)),
            ("`T` of `K` by `I`", &a),
        ),
        (
            "own class, Number",
            and(member("K<A> k;"), types(plain)),
            (BY_NUMBER, &a),
        ),
        (
            "own class with a known supertype",
            and(
                member("K<A> k;"),
                types("class B extends Object {\n}\n\nclass A extends B {\n}"),
            ),
            (BY_NUMBER, &a),
        ),
        (
            "String, own interface",
            and(by("I", "K<String> k;"), types(own)),
            ("`T` of `K` by `I`", STRING),
        ),
        ("full name", member("p.K<String> k;"), (BY_NUMBER, STRING)),
        (
            "imported from java.lang",
            vec![
                bounded("Number"),
                new(
                    "p/U.java",
                    "package p;\n\nimport java.lang.String;\nclass U { K<String> k; }\n",
                ),
            ],
            (BY_NUMBER, STRING),
        ),
        (
            "two uses",
            member("K<String> a;\n    K<String> b;"),
            (BY_NUMBER, "uses with type argument `String` at lines 4, 5"),
        ),
        (
            "two arguments",
            member("K<String> a;\n    K<Boolean> b;\n    K<Long> c;"),
            (
                BY_NUMBER,
                "uses with type arguments `Boolean`, `String` at lines 4, 5",
            ),
        ),
    ] {
        assert_found(name, &files, &[want]);
    }
}

#[test]
fn each_bounded_parameter_is_reported() {
    let k = edits(
        "p/K.java",
        &replaced(K, "<T>", "<S, T>"),
        "<S, T>",
        "<S extends Number, T extends Number>",
    );
    let u = new("p/U.java", &with("K<String, Boolean> k;"));
    let boolean = "a use with type argument `Boolean` at line 4";
    assert_found(
        "both",
        &[k, u],
        &[("`S` of `K` by `Number`", STRING), (BY_NUMBER, boolean)],
    );
}

#[test]
fn every_kind_of_generic_type_is_followed() {
    for (name, kind) in [
        ("interface", "interface K<T>"),
        ("record", "record K<T>(int n)"),
    ] {
        let k = replaced(K, "class K<T>", kind);
        let k = edits("p/K.java", &k, "<T>", "<T extends Number>");
        assert_found(name, &[k, new("p/U.java", USE)], &[(BY_NUMBER, STRING)]);
    }
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class Q {\n    static class K<T> {\n    }\n\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "K<String> b;"),
        ..edits("X.java", one, "K<T>", "K<T extends Number>")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let added = "a use with type argument `String` at line 7";
        let want = finding(("`T` of `Q.K` by `Number`", added), None, side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

#[test]
fn arguments_that_fit_or_are_unclear_are_not_reported() {
    let list = "import java.util.List;\n\n";
    no_finding(vec![
        ("wildcard", member("K<?> k;")),
        ("bounded wildcard", member("K<? extends Number> k;")),
        ("wildcard outside", member("K<? extends String> k;")),
        ("type variable", member("<V extends Number> void f(K<V> k) {}")),
        ("raw", member("K k;")),
        ("diamond", member("Object k = new K<>();")),
        ("Integer", member("K<Integer> k;")),
        ("Number", member("K<Number> k;")),
        ("array", member("K<String[]> k;")),
        ("full name", member("K<java.lang.String> k;")),
        (
            "own class that fits",
            and(member("K<A> k;"), types("abstract class A extends Number {\n}")),
        ),
        (
            "own class that fits in two steps",
            and(
                by("I", "K<A> k;"),
                types("interface I {}\ninterface J extends I {}\nclass B implements J {}\nclass A extends B {}"),
            ),
        ),
        (
            "unseen supertype",
            and(member("K<A> k;"), types("class A extends Unseen {\n}")),
        ),
        (
            "unseen supertype further up",
            and(
                member("K<A> k;"),
                types("class B extends Unseen {}\nclass A extends B {}"),
            ),
        ),
        (
            "supertype of the JDK outside the list",
            and(
                by("I", "K<A> k;"),
                types(&format!("{list}interface I {{}}\nabstract class A implements List<String> {{}}")),
            ),
        ),
        ("unseen argument", member("K<Unseen> k;")),
    ]);
}

#[test]
fn bounds_that_are_unclear_are_not_reported() {
    let two = replaced(K, "<T>", "<A, B>");
    let own = "interface I<T> {\n}";
    no_finding(vec![
        ("Object", by("Object", "K<String> k;")),
        ("Comparable<T>", by("Comparable<T>", "K<Object> k;")),
        ("own generic bound", and(by("I<T>", "K<String> k;"), types(own))),
        (
            "a type parameter",
            vec![
                edits("p/K.java", &two, "<A, B>", "<A, B extends A>"),
                new("p/U.java", &with("K<Integer, String> k;")),
            ],
        ),
        ("unseen", by("Unseen", "K<String> k;")),
        ("full name", by("java.lang.Number", "K<String> k;")),
    ]);
}

#[test]
fn a_name_that_may_mean_another_type_is_not_reported() {
    let u = |text: &str| {
        vec![
            bounded("Number"),
            new("p/U.java", &format!("package p;\n\n{text}\n")),
        ]
    };
    let k = |text: &str| {
        edits("p/K.java", text, "K<T>", "K<T extends Number>")
    };
    let nested = "package p;\n\nclass Q extends Unseen {\n    static class K<T> {\n    }\n\n    int a;\n\n    int b;\n}\n";
    no_finding(vec![
        (
            "Number is declared",
            and(member("K<String> k;"), types("class Number {\n}")),
        ),
        (
            "String is declared",
            and(member("K<String> k;"), types("class String extends Number {\n}")),
        ),
        (
            "Number is imported",
            vec![
                k(&replaced(K, "class", "import q.Number;\n\nclass")),
                new("p/U.java", USE),
            ],
        ),
        (
            "String is imported",
            u("import q.String;\n\nclass U {\n    K<String> k;\n}"),
        ),
        ("String is a type parameter", u("class U<String> {\n    K<String> k;\n}")),
        (
            "Number is a type parameter",
            vec![
                k(&replaced(K, "{\n", "{\n    <Number> void f() {}\n")),
                new("p/U.java", USE),
            ],
        ),
        (
            "a use where types are inherited",
            u("class U extends Unseen {\n    K<String> k;\n}"),
        ),
        (
            "K where types are inherited",
            vec![File {
                uses: replaced(nested, "int b;", "K<String> b;"),
                ..edits("p/Q.java", nested, "K<T>", "K<T extends Number>")
            }],
        ),
        (
            "K where types are inherited, a use outside",
            vec![File {
                uses: format!("{nested}\nclass V {{\n    Q.K<String> b;\n}}\n"),
                ..edits("p/Q.java", nested, "K<T>", "K<T extends Number>")
            }],
        ),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let left = replaced(USE, "class U", "class V");
    let other = "package p;\n\nclass P {\n}\n";
    let k = bounded("Number");
    let narrowed = |from: &str, to: &str| {
        edits("p/K.java", &replaced(K, "<T>", from), from, to)
    };
    let u = || new("p/U.java", USE);
    no_finding(vec![
        (
            "one side did both",
            vec![
                k.clone(),
                File {
                    changes: USE.into(),
                    ..same("p/U.java", "")
                },
                uses("p/P.java", other, &format!("{other}// K\n")),
            ],
        ),
        (
            "the changing side has one",
            vec![k.clone(), same("p/V.java", &left), u()],
        ),
        (
            "the use is in base",
            vec![
                k.clone(),
                same("p/U.java", USE),
                uses("p/P.java", other, &format!("{other}// K\n")),
            ],
        ),
        (
            "the old bound refuses it",
            vec![narrowed("<T extends Number>", "<T extends Integer>"), u()],
        ),
        (
            "the old bound is unseen",
            vec![narrowed("<T extends Unseen>", "<T extends Number>"), u()],
        ),
        (
            "both sides bound it",
            vec![
                File {
                    uses: k.changes.clone(),
                    ..k.clone()
                },
                u(),
            ],
        ),
        (
            "loosened",
            vec![
                narrowed("<T extends Number>", "<T>"),
                new("p/U.java", USE),
            ],
        ),
        (
            "the argument's class now fits",
            vec![
                bounded("I"),
                edits(
                    "p/A.java",
                    "package p;\n\ninterface I {\n}\n\nclass A {\n}\n",
                    "class A",
                    "class A implements I",
                ),
                new("p/U.java", &with("K<A> k;")),
            ],
        ),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let opaque = "package p;\n\nclass X {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    let files = and(member("K<String> k;"), same("p/X.java", opaque));
    let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
    for (side, ..) in SIDES {
        assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
        assert_eq!(findings(&files, &clean, side), []);
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = member("K<String> k;");
    for (side, ..) in SIDES {
        for texts in [
            [K.to_string(), USE.into()],
            [files[0].changes.clone(), with("K<Integer> k;")],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
