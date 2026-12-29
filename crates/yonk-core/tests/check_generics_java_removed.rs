//! A Java class, interface or record that loses a type parameter on one side,
//! and a use with the old number of type arguments that the other side adds
//! (bead yonk-1lp83.240). `check_generics_java.rs` has the added parameters.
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

/// `K<T>` becomes `K`.
fn plain(k: &str) -> File {
    edits("p/K.java", k, "K<T>", "K")
}

/// `K`, and a new `U` with `member` as line 4.
fn member(member: &str) -> Vec<File> {
    let u = replaced(USE, "K<String> k;", member);
    vec![plain(K), new("p/U.java", &u)]
}

/// `K`, and a new `U` that is `text` below its package.
fn user(text: &str) -> Vec<File> {
    vec![
        plain(K),
        new("p/U.java", &format!("package p;\n\n{text}\n")),
    ]
}

/// The same files in the default package.
fn unpackaged(files: Vec<File>) -> Vec<File> {
    let strip = |text: String| text.replacen("package p;\n\n", "", 1);
    let strip = |f: File| File {
        path: f.path,
        base: strip(f.base),
        changes: strip(f.changes),
        uses: strip(f.uses),
    };
    files.into_iter().map(strip).collect()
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

/// What one finding says: its path, how the type changed, and what the other
/// side added.
type Want<'a> = (Option<&'a str>, &'a str, &'a str);

fn finding((path, changed, added): Want, side: MergeSide) -> Finding {
    let (_, c, a) = SIDES[usize::from(side == MergeSide::Theirs)];
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "K".into(),
        side: Some(side),
        message: format!("{c} changed {changed}, but {a} added {added}"),
    }
}

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.changes, &f.uses, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for (side, ..) in SIDES {
        let want: Vec<Finding> = want.iter().map(|w| finding(*w, side)).collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the type)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

const U: Option<&str> = Some("p/U.java");
const TO_NONE: &str = "`K` from 1 type parameter to 0";

fn at(line: usize) -> String {
    format!("a use with 1 type argument at line {line}")
}

/// `yonk check` exits 2 on every kind but `BothEdited`.
#[test]
fn the_beads_case_is_reported() {
    let u = "class U {\n  int z() {\n    return 0;\n  }\n}\n";
    let used = "class U {\n  int z() {\n    return 0;\n  }\n\n  Object f(K<String> k) {\n    return k.v;\n  }\n}\n";
    let files = [
        File {
            path: "K.java",
            base: "class K<T> {\n  T v;\n}\n".into(),
            changes: "class K {\n  Object v;\n}\n".into(),
            uses: "class K<T> {\n  T v;\n}\n".into(),
        },
        uses("U.java", u, used),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for (side, message) in [
        (
            MergeSide::Ours,
            "ours changed `K` from 1 type parameter to 0, but theirs added a use with 1 type argument at line 6",
        ),
        (
            MergeSide::Theirs,
            "theirs changed `K` from 1 type parameter to 0, but ours added a use with 1 type argument at line 6",
        ),
    ] {
        let want = Finding {
            path: Some("U.java".into()),
            kind: FindingKind::BrokenReference,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn every_place_for_a_type_is_read() {
    for (name, files, line) in [
        ("field", member("K<String> k;"), 4),
        ("new", member("Object o = new K<String>();"), 4),
        ("extends", user("class U extends K<String> {\n}"), 3),
        ("argument", member("List<K<String>> k;"), 4),
    ] {
        assert_found(name, &files, &[(U, TO_NONE, &at(line))]);
        let files = unpackaged(files);
        assert_found(name, &files, &[(U, TO_NONE, &at(line - 2))]);
    }
}

#[test]
fn every_kind_of_generic_type_is_followed() {
    let interface = replaced(K, "class", "interface");
    let record = replaced(K, "class K<T>", "record K<T>(int n)");
    let two = replaced(K, "<T>", "<A, B>");
    let use_two = replaced(USE, "<String>", "<String, String>");
    let args = "a use with 2 type arguments at line 4";
    for (name, k, u, want) in [
        ("interface", plain(&interface), USE, (U, TO_NONE, &*at(4))),
        ("record", plain(&record), USE, (U, TO_NONE, &at(4))),
        (
            "class to enum",
            edits("p/K.java", K, "class K<T>", "enum K"),
            USE,
            (U, TO_NONE, &at(4)),
        ),
        (
            "two to one",
            edits("p/K.java", &two, "<A, B>", "<A>"),
            &use_two,
            (U, "`K` from 2 type parameters to 1", args),
        ),
        (
            "two to none",
            edits("p/K.java", &two, "<A, B>", ""),
            &use_two,
            (U, "`K` from 2 type parameters to 0", args),
        ),
    ] {
        assert_found(name, &[k, new("p/U.java", u)], &[want]);
    }
}

#[test]
fn a_use_in_another_package_is_reported() {
    let public = replaced(K, "class", "public class");
    let abroad = replaced(USE, "package p;", "package q;\n\nimport p.K;");
    assert_found(
        "another package",
        &[plain(&public), new("q/U.java", &abroad)],
        &[(Some("q/U.java"), TO_NONE, &at(6))],
    );
}

/// One file without a path, as the merge driver checks it.
#[test]
fn one_file_without_a_path_is_reported() {
    let one = "class Q {\n    static class K<T> {\n    }\n\n    int a;\n\n    int b;\n}\n";
    let f = File {
        uses: replaced(one, "int b;", "K<String> b;"),
        ..edits("X.java", one, "K<T>", "K")
    };
    let text = merged("one file", &f);
    for (side, ..) in SIDES {
        let (ours, theirs) = sides(&f, side);
        let want = finding((None, "`Q.K` from 1 type parameter to 0", &at(7)), side);
        assert_eq!(check(java(), &f.base, ours, theirs, &text), [want]);
    }
}

#[test]
fn the_raw_type_and_the_diamond_are_not_reported() {
    for (name, text) in [
        ("raw", "K k;"),
        ("raw new", "Object o = new K();"),
        ("diamond", "K k = new K<>();"),
    ] {
        no_finding(vec![
            (name, member(text)),
            (name, unpackaged(member(text))),
        ]);
    }
}

#[test]
fn a_name_that_may_mean_another_type_is_not_reported() {
    let import = replaced(USE, "package p;", "package p;\n\nimport q.K;");
    let imported = vec![plain(K), new("p/U.java", &import)];
    for (name, files) in [
        ("import", imported),
        (
            "nested K",
            user("class U {\n    K<String> k;\n\n    static class K<T> {\n    }\n}"),
        ),
        ("type parameter", user("class U<K> {\n    K<String> k;\n}")),
        (
            "unseen superclass",
            user("class U extends Unseen {\n    K<String> k;\n}"),
        ),
        ("qualified", member("q.K<String> k;")),
        (
            "another directory",
            vec![edits("a/K.java", K, "K<T>", "K"), new("b/U.java", USE)],
        ),
    ] {
        no_finding(vec![(name, files.clone()), (name, unpackaged(files))]);
    }
}

#[test]
fn the_default_package_and_a_named_one_do_not_mix() {
    let k = plain(K);
    let u = new("p/U.java", USE);
    let bare = |f: &File| unpackaged(vec![f.clone()]).remove(0);
    let at = |path, f: File| File { path, ..f };
    // Both files are in the source tree `src`.
    no_finding(vec![
        (
            "K has no package",
            vec![at("src/K.java", bare(&k)), at("src/p/U.java", u.clone())],
        ),
        (
            "U has no package",
            vec![at("src/p/K.java", k.clone()), at("src/U.java", bare(&u))],
        ),
    ]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let left = replaced(USE, "class U", "class V");
    let other = "package p;\n\nclass P {\n}\n";
    let k = plain(K);
    for (name, files) in [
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
            "the changing side left a use",
            vec![k.clone(), same("p/V.java", &left), new("p/U.java", USE)],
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
            "both sides removed it",
            vec![
                File {
                    uses: k.changes.clone(),
                    ..k.clone()
                },
                new("p/U.java", USE),
            ],
        ),
    ] {
        no_finding(vec![(name, files.clone()), (name, unpackaged(files))]);
    }
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    // Without a `package` only the name `K` shows that it may matter.
    for (opaque, bare) in [
        ("package p;\n\nclass X {\n    void (\n", false),
        ("class X {\n    K<String> k;\n    void (\n", true),
    ] {
        assert!(parse_entities(java(), opaque).is_err());
        let mut files = member("K<String> k;");
        if bare {
            files = unpackaged(files);
        }
        files.push(same("p/X.java", opaque));
        let clean: Vec<String> = files.iter().map(|f| merged("clean", f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files[..2], &clean[..2], side).len(), 1);
            assert_eq!(findings(&files, &clean, side), []);
        }
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    let files = [plain(K), new("p/U.java", USE)];
    let raw = replaced(USE, "<String>", "");
    for (side, ..) in SIDES {
        for texts in [
            [K.to_string(), USE.into()],
            [files[0].changes.clone(), raw.clone()],
        ] {
            assert_eq!(findings(&files, &texts, side), []);
        }
    }
}
