//! A Java enum to which one side adds a constant, and a `switch` expression the
//! other side adds that lists the old ones (bead yonk-1lp83.83).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// constant and on the side that adds the `switch`.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grows: String,
    uses: String,
}

fn file(path: &'static str, base: &str, grows: &str, uses: &str) -> File {
    File {
        path,
        base: base.into(),
        grows: grows.into(),
        uses: uses.into(),
    }
}

/// A file only the side that adds the constant changes.
fn grows(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, text, base)
}

/// A file only the side that adds the `switch` changes.
fn uses(path: &'static str, base: &str, text: &str) -> File {
    file(path, base, base, text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in\n{text}");
    text.replacen(from, to, 1)
}

/// The bead's case.
const K: &str = "package p;\n\npublic enum K {\n    A,\n    B\n}\n";
const K2: &str = "package p;\n\npublic enum K {\n    A,\n    B,\n    C\n}\n";
const U: &str = "package p;\n\npublic class U {\n}\n";
const G: &str = "    int g(K k) {
        return switch (k) {
            case A -> 1;
            case B -> 2;
        };
    }
";
const ARMS: &str = "{ case A -> 1; case B -> 2; }";

fn k() -> File {
    grows("p/K.java", K, K2)
}

/// `U` with these members.
fn u(members: &str) -> String {
    format!("package p;\n\npublic class U {{\n{members}}}\n")
}

/// The enum grows, and `U` gets these members.
fn adds(members: &str) -> Vec<File> {
    vec![k(), uses("p/U.java", U, &u(members))]
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.grows, &f.uses);
    assert_eq!(text, merge(&f.uses, &f.grows), "{name}");
    text
}

/// Every finding, of any kind, when `side` adds the constant.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.grows, &f.uses),
                MergeSide::Theirs => (&f.uses, &f.grows),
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

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// A finding: its path, what the enum gained, what doesn't cover it.
type Want<'a> = (&'a str, &'a str, &'a str);

const C: &str = "constant `C`";
const ONE: &str = "1 `switch` expression";
const TWO: &str = "2 `switch` expressions";

fn finding(
    path: Option<&str>,
    gained: &str,
    lacks: &str,
    (side, x, y): (MergeSide, &str, &str),
) -> Finding {
    let cover = if lacks == ONE { "doesn't" } else { "don't" };
    let it = if gained.starts_with("constants") {
        "every one of them"
    } else {
        "it"
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::MissingField,
        symbol: "K".into(),
        side: Some(side),
        message: format!("`K` gained {gained} in {x}, but {lacks} from {y} {cover} cover {it}"),
    }
}

/// Check git's merged text in both side orders: exactly these findings.
fn assert_found(name: &str, files: &[File], want: &[Want]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    let java = Language::from_path(Path::new("X.java")).unwrap();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.grows, &f.uses, m] {
            let parsed = parse_entities(java, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for sides in SIDES {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, gained, lacks)| finding(Some(path), gained, lacks, sides))
            .collect();
        let got = findings(files, &merged, sides.0);
        assert_eq!(got, want, "{name} ({:?} adds the constant)", sides.0);
    }
}

fn found_in_u(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[("p/U.java", C, ONE)]);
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
    let files = adds(G);
    let merged: Vec<String> = files.iter().map(|f| merged("bead", f)).collect();
    for ((side, ..), message) in SIDES.into_iter().zip([
        "`K` gained constant `C` in ours, but 1 `switch` expression from theirs doesn't cover it",
        "`K` gained constant `C` in theirs, but 1 `switch` expression from ours doesn't cover it",
    ]) {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::MissingField,
            symbol: "K".into(),
            side: Some(side),
            message: message.into(),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn an_enum_and_a_switch_in_one_file_are_reported() {
    let base = "enum K {\n    A,\n    B\n}\n\nclass U {\n    int n;\n}\n";
    let grown = replaced(base, "    B\n", "    B,\n    C\n");
    let used = replaced(base, "    int n;\n", &format!("    int n;\n{G}"));
    let f = file("U.java", base, &grown, &used);
    assert_found("one file", std::slice::from_ref(&f), &[("U.java", C, ONE)]);
    let java = Language::from_path(Path::new("U.java")).unwrap();
    let text = merged("one file", &f);
    let [ours, theirs] = SIDES;
    for (sides, a, b) in [(ours, &grown, &used), (theirs, &used, &grown)] {
        let got = check(java, base, a, b, &text);
        assert_eq!(got, [finding(None, C, ONE, sides)]);
    }
}

#[test]
fn each_way_to_write_the_enum_is_reported() {
    let with = |base: &str, grown: &str| {
        let [base, grown] = [base, grown].map(|t| format!("package p;\npublic enum K {t}\n"));
        vec![grows("p/K.java", &base, &grown), uses("p/U.java", U, &u(G))]
    };
    found_in_u(vec![
        ("one line", with("{ A, B }", "{ A, B, C }")),
        ("first", with("{ A, B }", "{ C, A, B }")),
        (
            "arguments",
            with(
                "{ A(1), B(2); K(int n) {} }",
                "{ A(1), B(2), C(3); K(int n) {} }",
            ),
        ),
        (
            "bodies",
            with(
                "{ A { int f() { return 1; } }, B; int f() { return 0; } }",
                "{ A { int f() { return 1; } }, B, C { }; int f() { return 0; } }",
            ),
        ),
        ("an annotation", with("{ A, B }", "{ A, B, @Deprecated C }")),
        (
            "an interface",
            with(
                "implements Runnable { A, B; public void run() {} }",
                "implements Runnable { A, B, C; public void run() {} }",
            ),
        ),
    ]);
    assert_found(
        "two constants",
        &with("{ A, B }", "{ A, B, C, D }"),
        &[("p/U.java", "constants `C`, `D`", ONE)],
    );
}

#[test]
fn an_enum_elsewhere_is_reported() {
    let q = "package q;\n\nimport p.K;\n\nclass V {\n}\n";
    let used = replaced(q, "V {\n", &format!("V {{\n{G}"));
    assert_found(
        "an import",
        &[k(), uses("q/V.java", q, &used)],
        &[("q/V.java", C, ONE)],
    );
    assert_found(
        "a test",
        &[
            grows("src/main/java/p/K.java", K, K2),
            uses("src/test/java/p/U.java", U, &u(G)),
        ],
        &[("src/test/java/p/U.java", C, ONE)],
    );
    let nested = u("    enum K { A, B }\n\n    int n;\n\n    int m;\n");
    let grown = replaced(&nested, "A, B", "A, B, C");
    let used = replaced(&nested, "    int m;\n", &format!("    int m;\n{G}"));
    found_in_u(vec![(
        "nested",
        vec![file("p/U.java", &nested, &grown, &used)],
    )]);
}

#[test]
fn each_written_selector_is_reported() {
    let g = |body: &str| adds(&format!("    int g(K[] all) {{\n        {body}\n    }}\n"));
    let field = |on: &str| {
        adds(&format!(
            "    int g() {{ return switch ({on}) {ARMS}; }}\n    private final K k = K.A;\n"
        ))
    };
    found_in_u(vec![
        (
            "a local",
            g(&format!("K k = all[0]; return switch (k) {ARMS};")),
        ),
        (
            "a for variable",
            g(&format!(
                "for (K k : all) {{ return switch (k) {ARMS}; }} return 0;"
            )),
        ),
        ("a field", field("k")),
        ("a field with this", field("this.k")),
        ("a comment", field("/* the */ k")),
        (
            "this past a parameter",
            adds(&format!(
                "    K k;\n    int g(int k) {{ return switch (this.k) {ARMS}; }}\n"
            )),
        ),
        (
            "a constructor",
            adds(&format!(
                "    U(K k) {{ this(switch (k) {ARMS}); }}\n    U(int n) {{}}\n"
            )),
        ),
        (
            "a nested class",
            adds(&format!("    static class V {{\n    {G}    }}\n")),
        ),
        (
            "a lambda",
            adds(&format!(
                "    java.util.function.IntSupplier g(K k) {{ return () -> switch (k) {ARMS}; }}\n"
            )),
        ),
    ]);
}

#[test]
fn each_position_of_an_expression_is_reported() {
    let g = |body: &str| {
        let body = replaced(body, "SWITCH", &format!("switch (k) {ARMS}"));
        adds(&format!("    int g(K k) {{\n        {body}\n    }}\n"))
    };
    found_in_u(vec![
        ("a local", g("int n = SWITCH; return n;")),
        ("an assignment", g("int n; n = SWITCH; return n;")),
        ("an argument", g("return Math.abs(SWITCH);")),
        ("parentheses", g("return (SWITCH);")),
        ("an operand", g("return 1 + SWITCH;")),
        ("a sign", g("return -SWITCH;")),
        ("a condition", g("return k == null ? 0 : SWITCH;")),
        ("a cast", g("return (int) SWITCH;")),
        ("an array", g("int[] n = { SWITCH }; return n[0];")),
        ("a yield", g("return switch (1) { default: yield SWITCH; };")),
        ("a throw", adds("    void g(K k) {\n        throw switch (k) { case A -> new Error(); case B -> new Error(); };\n    }\n")),
    ]);
}

#[test]
fn each_form_of_the_labels_is_reported() {
    let g = |arms: &str| {
        adds(&format!(
            "    int g(K k) {{\n        return switch (k) {{ {arms} }};\n    }}\n"
        ))
    };
    found_in_u(vec![
        ("two in one", g("case A, B -> 1;")),
        ("qualified", g("case K.A -> 1; case K.B -> 2;")),
        (
            "a block",
            g("case A -> { yield 1; } case B -> throw new Error();"),
        ),
        ("old style", g("case A: yield 1; case B: yield 2;")),
        ("old style, fall through", g("case A: case B: yield 2;")),
    ]);
}

#[test]
fn several_switches_in_a_file_have_one_finding() {
    let other = replaced(G, "g(", "h(");
    assert_found(
        "two methods",
        &adds(&format!("{G}{other}")),
        &[("p/U.java", C, TWO)],
    );
    let old = u(G);
    let twice = u(&format!("{G}{other}"));
    let v = replaced(&u(G), "class U", "class V");
    assert_found(
        "two files",
        &[k(), uses("p/U.java", U, &twice), uses("p/V.java", "", &v)],
        &[("p/U.java", C, TWO), ("p/V.java", C, ONE)],
    );
    // The first side completes the old one.
    let two = replaced(
        &old,
        "        };\n    }\n",
        "        };\n    }\n\n    int n;\n",
    );
    let complete = replaced(&two, "case B -> 2;", "case B, C -> 2;");
    let used = replaced(&two, "    int n;\n", &format!("    int n;\n{other}"));
    found_in_u(vec![(
        "one is complete",
        vec![k(), file("p/U.java", &two, &complete, &used)],
    )]);
}

#[test]
fn a_removed_default_is_reported() {
    let default = replaced(
        &u(G),
        "case B -> 2;\n",
        "case B -> 2;\n            default -> 3;\n",
    );
    found_in_u(vec![(
        "default",
        vec![k(), uses("p/U.java", &default, &u(G))],
    )]);
}

#[test]
fn each_side_can_break_the_other() {
    let base = "package p;\n\npublic enum K {\n    A,\n    X,\n    B\n}\n";
    let first = replaced(base, "    A,\n", "    C,\n    A,\n");
    let last = replaced(base, "    B\n", "    B,\n    D\n");
    let with = |new: &str| u(&replaced(G, "case B", &format!("case X, {new}, B")));
    let files = [
        file("p/K.java", base, &first, &last),
        uses("p/U.java", U, &with("D")),
        grows("p/V.java", "", &replaced(&with("C"), "class U", "class V")),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("both", f)).collect();
    let [ours, theirs] = SIDES;
    for (side, other) in [(ours, theirs), (theirs, ours)] {
        let mut want = vec![
            finding(Some("p/U.java"), C, ONE, side),
            finding(Some("p/V.java"), "constant `D`", ONE, other),
        ];
        let mut got = findings(&files, &merged, side.0);
        for found in [&mut want, &mut got] {
            found.sort_by(|a, b| a.path.cmp(&b.path));
        }
        assert_eq!(got, want);
    }
}

#[test]
fn a_switch_that_may_leave_constants_out_is_not_reported() {
    let g = |body: &str| {
        adds(&format!(
            "    void g(K k, Runnable r) {{\n        {body}\n    }}\n"
        ))
    };
    no_finding(vec![
        ("default", adds(&replaced(G, "case B ->", "default ->"))),
        ("default beside all", adds(&replaced(G, "case B -> 2;", "case B -> 2; default -> 3;"))),
        ("old default", adds("    int g(K k) { return switch (k) { case A: yield 1; case B: yield 2; default: yield 3; }; }\n")),
        ("an old statement", g("switch (k) { case A: r.run(); break; case B: break; }")),
        ("an arrow statement", g("switch (k) { case A -> r.run(); case B -> r.run(); }")),
        ("in an if", g("if (k != null) switch (k) { case A -> r.run(); case B -> r.run(); }")),
        ("in a lambda's block", g("r = () -> { switch (k) { case A -> r.run(); case B -> r.run(); } };")),
        ("in an arm", g("switch (k) { case A -> { switch (k) { case A: case B: } } case B -> r.run(); }")),
        ("a pattern", adds("    int g(K k) { return switch (k) { case A -> 1; case K x -> 2; }; }\n")),
        ("a guard", adds("    int g(K k) { return switch (k) { case A -> 1; case K x when x == K.B -> 2; case K x -> 3; }; }\n")),
        ("it covers the new one", adds("    int g(K k) { return switch (k) { case A, B, C -> 1; }; }\n")),
    ]);
}

#[test]
fn a_selector_without_a_written_type_is_not_reported() {
    let g = |body: &str| {
        adds(&format!(
            "    K f() {{ return K.A; }}\n    int g(K... all) {{\n        {body}\n    }}\n"
        ))
    };
    no_finding(vec![
        ("var", g(&format!("var k = f(); return switch (k) {ARMS};"))),
        ("a call", g(&format!("return switch (f()) {ARMS};"))),
        ("an element", g(&format!("return switch (all[0]) {ARMS};"))),
        ("a constant", g(&format!("return switch (K.A) {ARMS};"))),
        (
            "a lambda parameter",
            g(&format!(
                "java.util.function.ToIntFunction<K> h = k -> switch (k) {ARMS}; return 1;"
            )),
        ),
        (
            "an inferred parameter",
            g(&format!(
                "java.util.function.ToIntFunction<K> h = (k) -> switch (k) {ARMS}; return 1;"
            )),
        ),
        (
            "a name bound twice",
            g(&format!(
                "{{ String k = \"\"; }} K k = f(); return switch (k) {ARMS};"
            )),
        ),
        ("an unknown name", g(&format!("return switch (k) {ARMS};"))),
        (
            "a field of a local",
            g(&format!("U u = this; return switch (u.k) {ARMS};")),
        ),
    ]);
    let v = "package p;\n\nclass V {\n    K k;\n}\n";
    let inherits = "package p;\n\npublic class U extends V {\n}\n";
    let used = replaced(
        inherits,
        "V {\n",
        &format!("V {{\n    int g() {{ return switch (k) {ARMS}; }}\n"),
    );
    no_finding(vec![(
        "an inherited field",
        vec![k(), same("p/V.java", v), uses("p/U.java", inherits, &used)],
    )]);
}

#[test]
fn an_enum_name_that_may_mean_another_type_is_not_reported() {
    let in_u = |from: &str, to: &str| {
        let base = replaced(U, from, to);
        let used = replaced(&base, "{\n", &format!("{{\n{G}"));
        vec![k(), uses("p/U.java", &base, &used)]
    };
    let with = |mut files: Vec<File>, more: File| {
        files.push(more);
        files
    };
    no_finding(vec![
        ("an import", in_u("public", "import q.K;\n\npublic")),
        ("another package", vec![k(), uses("q/U.java", "package q;\n\npublic class U {\n}\n", &replaced(&u(G), "p;", "q;"))]),
        ("another module", vec![grows("a/p/K.java", K, K2), uses("b/p/U.java", U, &u(G))]),
        ("a type parameter", in_u("class U", "class U<K>")),
        ("an unseen superclass", in_u("class U", "class U extends V")),
        ("an unseen interface", in_u("class U", "class U implements q.V")),
        ("declared twice", with(adds(G), same("q/K.java", "package q;\n\npublic enum K {\n    A,\n    B\n}\n"))),
        ("a nested one", with(adds(G), same("q/V.java", "package q;\n\nclass V {\n    interface K {}\n}\n"))),
        ("a local one", adds(&format!("    int g() {{ enum K {{ A, B }} K k = K.A; return switch (k) {ARMS}; }}\n"))),
        ("a qualifier that is another type", adds("    int g(K k) { return switch (k) { case L.A -> 1; case L.B -> 2; }; }\n")),
        ("an anonymous class", adds(&format!("    Object g(K k) {{ return new V() {{ int h() {{ return switch (k) {ARMS}; }} }}; }}\n"))),
    ]);
    // A supertype without member types is no reason for doubt.
    found_in_u(vec![
        ("Runnable", in_u("class U", "class U implements Runnable")),
        (
            "a seen superclass",
            with(
                in_u("class U", "class U extends V"),
                same("p/V.java", "package p;\n\nclass V {\n}\n"),
            ),
        ),
    ]);
}

#[test]
fn an_enum_that_an_unparsable_file_may_declare_is_not_reported() {
    for (name, text, reported) in [
        ("the enum", "package p;\nenum K { void ( }\n", false),
        (
            "a class",
            "package p;\nclass Z { class K { void ( } }\n",
            false,
        ),
        ("another type", "package p;\nclass Z { void ( }\n", true),
    ] {
        let mut files = adds(G);
        files.push(same("p/Z.java", text));
        let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
        for sides in SIDES {
            let want = reported.then(|| finding(Some("p/U.java"), C, ONE, sides));
            let got = findings(&files, &merged, sides.0);
            assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "{name}");
        }
    }
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let only_a = u(&replaced(G, "            case B -> 2;\n", ""));
    let both = |base: &str, text: &str| file("p/K.java", base, text, text);
    let v = replaced(&only_a, "class U", "class V");
    let more = |files: Vec<File>, more: File| files.into_iter().chain([more]).collect::<Vec<_>>();
    no_finding(vec![
        ("one side did both", vec![k(), grows("p/U.java", U, &u(G))]),
        (
            "the other side did both",
            vec![uses("p/K.java", K, K2), uses("p/U.java", U, &u(G))],
        ),
        (
            "both sides added it",
            vec![both(K, K2), uses("p/U.java", U, &u(G))],
        ),
        (
            "no constant",
            vec![same("p/K.java", K), uses("p/U.java", U, &u(G))],
        ),
        ("an old switch", vec![k(), same("p/U.java", &u(G))]),
        ("incomplete in base", more(adds(G), same("p/V.java", &v))),
        (
            "incomplete on its side",
            adds(&replaced(G, "            case B -> 2;\n", "")),
        ),
        (
            "incomplete on the first side",
            more(
                adds(G),
                grows("p/V.java", "", &replaced(&u(G), "class U", "class V")),
            ),
        ),
    ]);
}

#[test]
fn a_change_of_anything_else_is_not_reported() {
    let method = |n: u8| {
        format!(
            "package p;\n\npublic enum K {{\n    A,\n    B;\n    int f() {{ return {n}; }}\n}}\n"
        )
    };
    let old = u(G);
    no_finding(vec![
        (
            "a method of the enum",
            vec![
                grows("p/K.java", &method(1), &method(2)),
                uses("p/U.java", U, &u(G)),
            ],
        ),
        ("a field", adds("    int n;\n")),
        (
            "the enum's side completes it",
            vec![
                k(),
                file(
                    "p/U.java",
                    &old,
                    &replaced(&old, "B -> 2", "B, C -> 2"),
                    &replaced(&old, "public class", "public final class"),
                ),
            ],
        ),
    ]);
}
