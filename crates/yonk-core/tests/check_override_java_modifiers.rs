//! A Java method that one side makes static or more visible, or an interface's
//! method whose return type it changes, and an override that the other side
//! adds to fit the old one (bead yonk-1lp83.362).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// supertype and on the side that adds the override.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changes: String,
    adds: String,
}

/// The other side's file in base.
const U: &str = "package p;\n\nclass U {}\n";

/// A file only the side that changes the supertype edits.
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

/// The type `text` in the package `p`.
fn p(text: &str) -> String {
    format!("package p;\n\n{text}\n")
}

/// The class `K` with `member`.
fn class(member: &str) -> String {
    p(&format!("public class K {{\n    {member}\n}}"))
}

/// The interface `K` with `member`.
fn iface(member: &str) -> String {
    p(&format!("interface K {{ {member} }}"))
}

/// `K` changed from `old` to `new`, and `sub` in place of `U`.
fn case(old: &str, new: &str, sub: &str, more: Vec<File>) -> Vec<File> {
    let mut files = vec![edits("p/K.java", old, new), adds("p/U.java", U, &p(sub))];
    files.extend(more);
    files
}

/// The method of a class made static.
fn made_static(sub: &str, more: Vec<File>) -> Vec<File> {
    case(&class("void run() {}"), &class("static void run() {}"), sub, more)
}

/// The method of a class made public, from protected.
fn made_public(sub: &str, more: Vec<File>) -> Vec<File> {
    let (old, new) = ("protected void run() {}", "public void run() {}");
    case(&class(old), &class(new), sub, more)
}

/// The return type of an interface's method changed.
fn retyped(sub: &str, more: Vec<File>) -> Vec<File> {
    case(&iface("int run();"), &iface("String run();"), sub, more)
}

const STATIC: &str = "class U extends K { @Override void run() {} }";
const WEAKER: &str = "class U extends K { @Override protected void run() {} }";
const PLAIN: &str = "class U implements K { public int run() { return 2; } }";

/// What a finding says the one side did, and what the other added.
type Want<'a> = (&'a str, &'a str);

const STATIC_SAYS: Want = ("made `K.run` static", "an `@Override` of it in `U`");
const WEAKER_SAYS: Want = (
    "made `K.run` public",
    "an `@Override` of it that is protected in `U`",
);
const PLAIN_SAYS: Want = (
    "changed the return type of `K.run` from `int` to `String`",
    "an implementation of it that returns `int` in `U`",
);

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

/// Every finding, of any kind, when `changer` changes the supertype.
fn findings(files: &[File], merged: &[String], changer: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match changer {
                MergeSide::Ours => (&f.changes, &f.adds),
                MergeSide::Theirs => (&f.adds, &f.changes),
            };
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
    for (side, changer, adder) in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(did, added)| Finding {
                path: Some("p/U.java".into()),
                kind: FindingKind::BrokenReference,
                symbol: "run".into(),
                side: Some(side),
                message: format!("{changer} {did}, but {adder} added {added}"),
            })
            .collect();
        let got = findings(files, &merged, side);
        assert_eq!(got, want, "{name} ({side:?} changed the supertype)");
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, None);
    }
}

/// The bead's texts as they are. `yonk check` exits 2 on every kind but
/// `BothEdited`.
#[test]
fn the_beads_cases_are_reported_once() {
    for (name, base, changes, sub, message) in [
        (
            "java-override-static",
            "package p;\n\npublic class K {\n    void run() {}\n}\n",
            "package p;\n\npublic class K {\n    static void run() {}\n}\n",
            "package p;\n\nclass U extends K { @Override void run() {} }\n",
            "ours made `K.run` static, but theirs added an `@Override` of it in `U`",
        ),
        (
            "java-override-weaker",
            "package p;\n\npublic class K {\n    protected void run() {}\n}\n",
            "package p;\n\npublic class K {\n    public void run() {}\n}\n",
            "package p;\n\nclass U extends K { @Override protected void run() {} }\n",
            "ours made `K.run` public, but theirs added an `@Override` of it that is protected \
             in `U`",
        ),
        (
            "java-iface-return",
            "package p;\n\ninterface K { int run(); }\n",
            "package p;\n\ninterface K { String run(); }\n",
            "package p;\n\nclass U implements K { public int run() { return 2; } }\n",
            "ours changed the return type of `K.run` from `int` to `String`, but theirs added an \
             implementation of it that returns `int` in `U`",
        ),
    ] {
        let files = [edits("p/K.java", base, changes), adds("p/U.java", U, sub)];
        let got = findings(&files, &[changes.into(), sub.into()], MergeSide::Ours);
        let messages: Vec<&str> = got.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(messages, [message], "{name}");
    }
    assert_found("static", &made_static(STATIC, vec![]), Some(STATIC_SAYS));
    assert_found("weaker", &made_public(WEAKER, vec![]), Some(WEAKER_SAYS));
    assert_found("interface", &retyped(PLAIN, vec![]), Some(PLAIN_SAYS));
}

#[test]
fn every_raised_access_is_reported() {
    for (old, new, sub, did, added) in [
        ("", "protected ", "", "protected", "package-private"),
        ("", "public ", "", "public", "package-private"),
        ("", "public ", "protected ", "public", "protected"),
        ("protected ", "public ", "protected ", "public", "protected"),
    ] {
        let k = |access: &str| class(&format!("{access}void run() {{}}"));
        let sub = format!("class U extends K {{ @Override {sub}void run() {{}} }}");
        let did = format!("made `K.run` {did}");
        let added = format!("an `@Override` of it that is {added} in `U`");
        let files = case(&k(old), &k(new), &sub, vec![]);
        assert_found(&format!("{old}-> {new}"), &files, Some((&did, &added)));
    }
}

#[test]
fn a_static_method_of_any_supertype_is_reported() {
    let middle = same("p/M.java", &p("class M extends K {}"));
    let grandchild = "class U extends M { @Override void run() {} }";
    assert_found(
        "grandparent",
        &made_static(grandchild, vec![middle]),
        Some(STATIC_SAYS),
    );
    let implements = "class U implements K { @Override public void run() {} }";
    let files = case(
        &iface("void run();"),
        &iface("static void run() {}"),
        implements,
        vec![],
    );
    assert_found("interface", &files, Some(STATIC_SAYS));
    // The first of the two is said.
    let files = case(
        &class("void run() {}"),
        &class("public static void run() {}"),
        STATIC,
        vec![],
    );
    assert_found("public too", &files, Some(STATIC_SAYS));
}

#[test]
fn every_kind_of_implementer_is_reported() {
    for (name, sub) in [
        ("enum", "enum U implements K { A; public int run() { return 2; } }"),
        ("record", "record U(int x) implements K { public int run() { return 2; } }"),
        ("abstract", "abstract class U implements K { public int run() { return 2; } }"),
    ] {
        assert_found(name, &retyped(sub, vec![]), Some(PLAIN_SAYS));
    }
    let i = same("p/I.java", &p("interface I { void go(); }"));
    let two = "abstract class U implements I, K { public int run() { return 2; } }";
    assert_found("two interfaces", &retyped(two, vec![i]), Some(PLAIN_SAYS));
}

/// `K.run` and the `run` of `U` with these parameters, `K`'s return type
/// changed.
fn with_params(k: &str, u: &str) -> Vec<File> {
    let sub = PLAIN.replace("run()", &format!("run({u})"));
    let k = |returns: &str| iface(&format!("{returns} run({k});"));
    case(&k("int"), &k("String"), &sub, vec![])
}

/// `run(q.Item)` is another method than `K.run(p.Item)`, so it may return
/// what it likes.
#[test]
fn an_overload_with_a_type_of_the_same_name_is_not_reported() {
    let items = || {
        vec![
            same("p/Item.java", &p("public class Item {}")),
            same("q/Item.java", "package q;\n\npublic class Item {}\n"),
        ]
    };
    let in_abstract = |k: &str, u: &str| {
        let mut files = with_params(k, u);
        for file in &mut files {
            file.adds = file.adds.replace("class U implements", "abstract class U implements");
        }
        files.extend(items());
        files
    };
    let imported = |mut files: Vec<File>| {
        for file in &mut files {
            if file.path == "p/U.java" {
                file.adds = file.adds.replace("package p;\n", "package p;\n\nimport q.Item;\n");
            }
        }
        files
    };
    let under_default = |u: &str| {
        case(
            &iface("default int run(Item x) { return 1; }"),
            &iface("default String run(Item x) { return null; }"),
            &PLAIN.replace("run()", &format!("run({u})")),
            items(),
        )
    };
    no_finding(vec![
        ("qualified", in_abstract("Item x", "q.Item x")),
        ("imported", imported(in_abstract("Item x", "Item x"))),
        ("default method, qualified", under_default("q.Item x")),
        ("default method, imported", imported(under_default("Item x"))),
        ("array", in_abstract("Item[] x", "q.Item[] x")),
        ("mixed", in_abstract("int n, Item x", "int n, q.Item x")),
    ]);
}

#[test]
fn an_implementation_with_primitive_parameters_is_reported() {
    for (k, u) in [
        ("int x", "int x"),
        ("int x", "int other"),
        ("long[] a, boolean b", "long[] a, boolean b"),
        ("int... xs", "int... xs"),
    ] {
        assert_found(&format!("({k}), ({u})"), &with_params(k, u), Some(PLAIN_SAYS));
    }
}

/// `@Override` says that the method is no overload.
#[test]
fn a_class_as_a_parameter_needs_an_override() {
    let mut files = with_params("String x", "String x");
    assert_found("without", &files, None);
    for file in &mut files {
        file.adds = file.adds.replace("public int", "@Override public int");
    }
    let added = "an `@Override` of it that returns `int` in `U`";
    assert_found("with", &files, Some((PLAIN_SAYS.0, added)));
}

#[test]
fn a_subtype_as_the_return_type_is_not_reported() {
    let sub = "class U implements K { public Integer run() { return 2; } }";
    let files = case(&iface("Object run();"), &iface("Number run();"), sub, vec![]);
    no_finding(vec![("Integer is a Number", files)]);
}

/// Legal, or already refused without the other side.
#[test]
fn a_private_or_static_method_is_not_reported() {
    let sub = |head: &str, method: &str| format!("class U {head} K {{ {method} }}");
    no_finding(vec![
        (
            "static under static",
            made_static(&sub("extends", "@Override static void run() {}"), vec![]),
        ),
        (
            "private under static",
            made_static(&sub("extends", "@Override private void run() {}"), vec![]),
        ),
        (
            "static under public",
            made_public(&sub("extends", "@Override static void run() {}"), vec![]),
        ),
        (
            "private under public",
            made_public(&sub("extends", "@Override private void run() {}"), vec![]),
        ),
        (
            "static under an interface",
            retyped(&sub("implements", "public static int run() { return 2; }"), vec![]),
        ),
        (
            "private under an interface",
            retyped(&sub("implements", "private int run() { return 2; }"), vec![]),
        ),
    ]);
}

#[test]
fn an_unseen_supertype_is_not_reported() {
    let i = |sub: &str| sub.replace(" { ", " implements Unseen { ");
    let unseen_up = |member: &str| class(member).replace("class K", "class K extends Unseen");
    no_finding(vec![
        ("static, interface", made_static(&i(STATIC), vec![])),
        ("weaker, interface", made_public(&i(WEAKER), vec![])),
        (
            "return, interface",
            retyped(&PLAIN.replace("implements K", "implements K, Unseen"), vec![]),
        ),
        (
            "return, superclass",
            retyped(&PLAIN.replace("implements K", "extends Unseen implements K"), vec![]),
        ),
        (
            "static, above K",
            case(
                &unseen_up("void run() {}"),
                &unseen_up("static void run() {}"),
                STATIC,
                vec![],
            ),
        ),
        (
            "K itself",
            vec![
                edits("p/J.java", &class("void run() {}").replace('K', "J"), &class("static void run() {}").replace('K', "J")),
                adds("p/U.java", U, &p(STATIC)),
            ],
        ),
    ]);
}

/// Each change with its override: name, files.
fn all() -> [(&'static str, Vec<File>); 3] {
    [
        ("static", made_static(STATIC, vec![])),
        ("weaker", made_public(WEAKER, vec![])),
        ("return", retyped(PLAIN, vec![])),
    ]
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    for (name, files) in all() {
        let [k, u] = files.as_slice() else {
            panic!("{name}");
        };
        let twin = u.adds.replace("class U", "class C");
        let other = adds("p/P.java", "", &p("class P { @Override public String toString() { run(); } }"));
        for (what, files) in [
            (
                "changed alone",
                vec![k.clone(), same("p/U.java", U)],
            ),
            (
                "added alone",
                vec![same("p/K.java", &k.base), u.clone()],
            ),
            (
                "one side did both",
                vec![k.clone(), edits("p/U.java", U, &u.adds), other],
            ),
            (
                "the same break in base",
                vec![
                    same("p/K.java", &k.changes),
                    same("p/C.java", &twin),
                    u.clone(),
                ],
            ),
            (
                "the same break on the side that changed it",
                vec![k.clone(), u.clone(), same("p/C.java", &twin)],
            ),
            (
                "the override was in base",
                vec![k.clone(), same("p/U.java", &u.adds)],
            ),
        ] {
            assert_found(&format!("{name}: {what}"), &files, None);
        }
    }
}

/// The side that adds the override does not compile alone: it fits the method
/// the other side changes, but not that of another supertype.
#[test]
fn an_override_that_another_supertype_already_refused_is_not_reported() {
    let m = |member: &str| {
        let text = format!("class M extends K {{ {member} }}");
        vec![same("p/M.java", &p(&text))]
    };
    let i = |member: &str| {
        let text = format!("interface I {{ {member} }}");
        vec![same("p/I.java", &p(&text))]
    };
    let b = |member: &str| {
        let text = format!("class B {{ {member} }}");
        vec![same("p/B.java", &p(&text))]
    };
    let under_m = |sub: &str| sub.replace("extends K", "extends M");
    let and_i = |sub: &str| sub.replace("extends K", "extends K implements I");
    let under_b = PLAIN.replace("implements K", "extends B implements K");
    let marked = |sub: &str| sub.replace("public int", "@Override public int");
    let string = "public String run() { return null; }";
    no_finding(vec![
        (
            "weaker, a middle class is public",
            made_public(&under_m(WEAKER), m("public void run() {}")),
        ),
        (
            "weaker, a second interface is public",
            made_public(&and_i(WEAKER), i("void run();")),
        ),
        (
            "weaker, a second interface returns int",
            made_public(&and_i(WEAKER), i("int run();")),
        ),
        (
            "return, a superclass clashes",
            retyped(&under_b, b(string)),
        ),
        (
            "return, a superclass clashes, @Override",
            retyped(&marked(&under_b), b(string)),
        ),
        (
            "return, a second interface clashes",
            retyped(&PLAIN.replace("implements K", "implements K, I"), i("String run();")),
        ),
        (
            "static, a middle class is static",
            made_static(&under_m(STATIC), m("static void run() {}")),
        ),
        (
            "static, weaker than K before",
            case(
                &class("public void run() {}"),
                &class("public static void run() {}"),
                STATIC,
                vec![],
            ),
        ),
        (
            "static, returned another type before",
            made_static(&STATIC.replace("void run() {}", "int run() { return 2; }"), vec![]),
        ),
    ]);
    // Legal before the merge: a class does not inherit an interface's static
    // method.
    assert_found(
        "a static method of a second interface",
        &made_static(&and_i(STATIC), i("static void run() {}")),
        Some(STATIC_SAYS),
    );
    assert_found(
        "a middle class without the method",
        &made_public(&under_m(WEAKER), m("")),
        Some(WEAKER_SAYS),
    );
}

#[test]
fn an_unclear_or_legal_case_is_not_reported() {
    let twice = || vec![same("q/K.java", "package q;\n\nclass K {}\n")];
    let interface = |member: &str| vec![same("p/I.java", &p(&format!("interface I {{ {member} }}")))];
    let and_i = |sub: &str| {
        sub.replace("extends K", "extends K implements I")
            .replace("implements K", "implements K, I")
    };
    let base = |member: &str| vec![same("p/B.java", &p(&format!("class B {{ {member} }}")))];
    let public = "class U extends K { @Override public void run() {} }";
    let q = |access: &str| {
        let sub = format!("package q;\n\nimport p.K;\n\nclass U extends K {{ @Override {access}void run() {{}} }}\n");
        adds("q/U.java", "", &sub)
    };
    let k = |old: &str, new: &str| edits("p/K.java", &class(old), &class(new));
    no_finding(vec![
        ("static, K twice", made_static(STATIC, twice())),
        ("weaker, K twice", made_public(WEAKER, twice())),
        ("return, K twice", retyped(PLAIN, twice())),
        (
            "static, another supertype fits",
            made_static(&and_i(public), interface("void run();")),
        ),
        (
            "return, another supertype fits",
            retyped(&and_i(PLAIN), interface("int run();")),
        ),
        (
            "weaker, another supertype fits",
            case(
                &class("protected void run() {}").replace("class K", "class K extends B"),
                &class("public void run() {}").replace("class K", "class K extends B"),
                WEAKER,
                base("protected void run() {}"),
            ),
        ),
        ("already public", made_public(public, vec![])),
        (
            "static, another package",
            vec![k("void run() {}", "static void run() {}"), q("")],
        ),
        (
            "weaker, another package",
            vec![k("void run() {}", "protected void run() {}"), q("")],
        ),
        (
            "a plain method of a subclass",
            case(
                &class("public int run() { return 1; }"),
                &class("public String run() { return null; }"),
                &PLAIN.replace("implements", "extends"),
                vec![],
            ),
        ),
        (
            "a plain method and a static one of the interface",
            case(
                &iface("int run();"),
                &iface("static int run() { return 1; }"),
                PLAIN,
                vec![],
            ),
        ),
        (
            "a plain method under an indirect interface",
            retyped(
                &PLAIN.replace("implements K", "implements M"),
                vec![same("p/M.java", &p("interface M extends K {}"))],
            ),
        ),
        (
            "an interface's method written public",
            case(
                &iface("void run();"),
                &iface("public void run();"),
                "class U implements K { @Override public void run() {} }",
                vec![],
            ),
        ),
        (
            "other parameters",
            case(
                &class("void run() {}\n\n    void run(int x) {}"),
                &class("void run() {}\n\n    public static void run(int x) {}"),
                STATIC,
                vec![],
            ),
        ),
        (
            "K was a class",
            case(
                &p("abstract class K { abstract int run(); }"),
                &iface("String run();"),
                PLAIN,
                vec![],
            ),
        ),
    ]);
}

/// It may declare K too.
#[test]
fn a_file_that_can_not_be_read_keeps_the_check_silent() {
    let opaque = "package p;\n\nclass K {\n    void (\n";
    assert!(parse_entities(java(), opaque).is_err());
    for (name, mut files) in all() {
        let mut texts: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &texts, side).len(), 1, "{name}");
        }
        files.push(same("p/O.java", opaque));
        texts.push(opaque.into());
        for (side, ..) in SIDES {
            assert_eq!(findings(&files, &texts, side), [], "{name}");
        }
    }
}

#[test]
fn a_resolved_merge_is_not_reported() {
    for ((name, files), fixed) in all().into_iter().zip([
        "class U extends K { void go() {} }",
        "class U extends K { @Override public void run() {} }",
        "class U implements K { public String run() { return null; } }",
    ]) {
        let [k, u] = files.as_slice() else {
            panic!("{name}");
        };
        for (side, ..) in SIDES {
            for texts in [[k.changes.clone(), p(fixed)], [k.base.clone(), u.adds.clone()]] {
                assert_eq!(findings(&files, &texts, side), [], "{name}: {texts:?}");
            }
        }
    }
}
