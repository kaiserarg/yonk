//! A Java enum to which one side adds a constant, and a `switch` on a call
//! `F.get()` that returns it, which the other side adds and which lists the old
//! constants (bead yonk-1lp83.363).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
const K: &str = "package p;\n\nenum K { A, B; static K get() { return A; } }\n";
const K2: &str = "package p;\n\nenum K { A, B, C; static K get() { return A; } }\n";
const U: &str = "package p;\n\nclass U {}\n";
const USED: &str = "package p;\n\nclass U { int f() { return switch (K.get()) { case A -> 1; case B -> 2; }; } }\n";
const ARMS: &str = "{ case A -> 1; case B -> 2; }";
/// The enum without the method.
const PLAIN: &str = "package p;\n\nenum K { A, B }\n";
/// Another type with the method.
const F: &str = "package p;\n\nclass F { static K get() { return K.A; } }\n";

fn k() -> File {
    grows("p/K.java", K, K2)
}

/// `text`, to which one side adds the constant `C`.
fn k_as(text: &str) -> File {
    grows("p/K.java", text, &replaced(text, "A, B", "A, B, C"))
}

/// The enum with these members.
fn k_with(members: &str) -> File {
    k_as(&format!("package p;\n\nenum K {{ A, B; {members} }}\n"))
}

/// The other side adds a `switch` on `on` to `U`.
fn u_on(on: &str) -> File {
    uses("p/U.java", U, &replaced(USED, "K.get()", on))
}

/// The other side adds the class `U` as `text`, with `SWITCH` in it replaced.
fn u_as(text: &str) -> File {
    let switch = format!("switch (K.get()) {ARMS}");
    let text = replaced(text, "SWITCH", &switch);
    uses("p/U.java", U, &format!("package p;\n\n{text}\n"))
}

/// The enum without the method, the type `F`, and a `switch` on `F.get()`.
fn by_f(f: &str) -> Vec<File> {
    let f = same("p/F.java", &format!("package p;\n\n{f}\n"));
    vec![k_as(PLAIN), f, u_on("F.get()")]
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
    let files = [k(), uses("p/U.java", U, USED)];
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
fn a_static_method_of_any_type_is_reported() {
    let g = "package p;\n\nclass G { static K other() { return K.A; } int n; }\n";
    let extends = by_f("class F extends G { static K get() { return K.A; } }");
    found_in_u(vec![
        ("another class", vec![k_as(PLAIN), same("p/F.java", F), u_on("F.get()")]),
        ("an interface", by_f("interface F { static K get() { return K.A; } }")),
        ("a record", by_f("record F(int n) { static K get() { return K.A; } }")),
        ("a seen superclass", extends.into_iter().chain([same("p/G.java", g)]).collect()),
        (
            "declared after the use",
            vec![
                k_as(PLAIN),
                uses(
                    "p/U.java",
                    U,
                    &format!("package p;\n\nclass U {{ int f() {{ return switch (F.get()) {ARMS}; }} }}\n\nclass F {{ static K get() {{ return K.A; }} }}\n"),
                ),
            ],
        ),
        (
            "an argument",
            vec![k_with("static K of(int n) { return A; }"), u_on("K.of(1)")],
        ),
        (
            "Runnable",
            vec![
                k_as("package p;\n\nenum K implements Runnable { A, B; public void run() {} static K get() { return A; } }\n"),
                u_on("K.get()"),
            ],
        ),
        ("another method", vec![k_with("static K get() { return A; } K next() { return B; }"), u_on("K.get()")]),
        ("comments", vec![k(), u_on("K /* a */ . /* b */ get( /* c */ )")]),
        ("another variable", vec![k(), u_as("class U { int k; int f(int n) { return SWITCH; } }")]),
    ]);
    let twice = u_as("class U { int f() { return SWITCH; } int g() { return switch (K.get()) { case A, B -> 1; }; } }");
    assert_found("two", &[k(), twice], &[("p/U.java", C, TWO)]);
}

#[test]
fn an_import_of_the_methods_type_is_reported() {
    let public = |text: &str| replaced(text, "enum K", "public enum K");
    let v = "package q;\n\nimport p.K;\n\nclass V {}\n";
    let used = replaced(
        v,
        "{}",
        &format!("{{ int f() {{ return switch (K.get()) {ARMS}; }} }}"),
    );
    let files = [k_as(&public(K)), uses("q/V.java", v, &used)];
    assert_found("an import", &files, &[("q/V.java", C, ONE)]);
}

#[test]
fn a_method_that_returns_a_sealed_interface_is_reported() {
    let i = "package p;\n\nsealed interface I permits A {}\n";
    let b = "package p;\n\nfinal class B {}\n";
    let files = [
        grows("p/I.java", i, &replaced(i, "permits A", "permits A, B")),
        same("p/A.java", "package p;\n\nfinal class A implements I {}\n"),
        grows("p/B.java", b, &replaced(b, "class B", "class B implements I")),
        same("p/F.java", "package p;\n\nclass F { static I get() { return new A(); } }\n"),
        uses(
            "p/U.java",
            U,
            "package p;\n\nclass U { int f() { return switch (F.get()) { case A a -> 1; }; } }\n",
        ),
    ];
    let merged: Vec<String> = files.iter().map(|f| merged("sealed", f)).collect();
    for (side, x, y) in SIDES {
        let want = Finding {
            path: Some("p/U.java".into()),
            kind: FindingKind::MissingField,
            symbol: "I".into(),
            side: Some(side),
            message: format!(
                "`I` gained permitted subtype `B` in {x}, but 1 `switch` from {y} doesn't cover it"
            ),
        };
        assert_eq!(findings(&files, &merged, side), [want]);
    }
}

#[test]
fn a_switch_that_may_leave_constants_out_is_not_reported() {
    let body = |body: &str| {
        let text = format!("package p;\n\nclass U {{ int f() {{ {body} }} }}\n");
        vec![k(), uses("p/U.java", U, &text)]
    };
    no_finding(vec![
        ("default", body("return switch (K.get()) { case A -> 1; case B -> 2; default -> 3; };")),
        ("an arrow statement", body("switch (K.get()) { case A -> f(); case B -> f(); } return 1;")),
        ("an old statement", body("switch (K.get()) { case A: return 1; case B: return 2; } return 3;")),
        ("all constants", body("return switch (K.get()) { case A, B, C -> 1; };")),
    ]);
}

#[test]
fn a_method_that_may_be_another_or_return_another_type_is_not_reported() {
    let of = |members: &str, on: &str| vec![k_with(members), u_on(on)];
    let get = |members: &str| of(members, "K.get()");
    let extends = |g: Option<&str>| {
        let mut files = by_f("class F extends G { static K get() { return K.A; } }");
        files.extend(g.map(|g| same("p/G.java", g)));
        files
    };
    let overloaded = replaced(K2, "} }", "} static K get(int n) { return B; } }");
    no_finding(vec![
        ("overloaded", get("static K get() { return A; } static K get(int n) { return B; }")),
        ("an overload of an instance", get("static K get() { return A; } K get(int n) { return B; }")),
        ("the first side overloads it", vec![grows("p/K.java", K, &overloaded), u_on("K.get()")]),
        (
            "a superclass overloads it",
            extends(Some("package p;\n\nclass G { static K get(int n) { return K.B; } }\n")),
        ),
        ("an unseen superclass", extends(None)),
        ("not static", get("K get() { return A; }")),
        ("private", get("private static K get() { return A; }")),
        ("variable arguments", get("static K get(int... n) { return A; }")),
        ("too few arguments", get("static K get(int n) { return A; }")),
        ("too many arguments", of("static K get() { return A; }", "K.get(1)")),
        ("no such method", of("static K get() { return A; }", "K.got()")),
        ("an array", get("static K[] get() { return values(); }")),
        ("an array after the name", get("static K get()[] { return values(); }")),
        ("a qualified type", get("static p.K get() { return A; }")),
        ("Object", get("static Object get() { return A; }")),
        ("its own type parameter", get("static <K> K get() { return null; }")),
        ("valueOf", of("static K valueOf(int n) { return A; }", "K.valueOf(1)")),
    ]);
}

#[test]
fn a_receiver_that_may_not_be_the_type_is_not_reported() {
    let in_u = |text: &str| vec![k(), u_as(text)];
    let import = |import: &str| {
        let base = replaced(U, "class", &format!("{import}\n\nclass"));
        let used = replaced(USED, "class", &format!("{import}\n\nclass"));
        vec![k(), uses("p/U.java", &base, &used)]
    };
    let another = "package q;\n\nenum K { A, B }\n";
    no_finding(vec![
        ("a parameter", in_u("class U { int f(U K) { return SWITCH; } }")),
        ("a local", in_u("class U { int f() { U K = this; return SWITCH; } }")),
        ("a lambda parameter", in_u("class U { int f() { g(K -> 1); return SWITCH; } }")),
        ("a field", in_u("class U { U K; int f() { return SWITCH; } }")),
        ("a field of the class around", in_u("class U { static U K; static class V { int f() { return SWITCH; } } }")),
        ("a constant of an interface", in_u("class U implements V { int f() { return SWITCH; } }\n\ninterface V { U K = null; }")),
        ("an enum constant", in_u("enum U { K; int f() { return SWITCH; } }")),
        ("a record component", in_u("record U(V K) { int f() { return SWITCH; } }")),
        ("a component with variable arguments", in_u("record U(V... K) { int f() { return SWITCH; } }")),
        ("a type parameter", in_u("class U<K> { int f() { return SWITCH; } }")),
        ("an unseen superclass", in_u("class U extends V { int f() { return SWITCH; } }")),
        ("a static import", import("import static q.X.K;")),
        ("a static import of all", import("import static q.X.*;")),
        ("an import", import("import q.K;")),
        ("declared twice", vec![k(), same("q/K.java", another), u_on("K.get()")]),
    ]);
}

#[test]
fn another_form_of_the_call_is_not_reported() {
    let own = format!("class U {{ static K get() {{ return K.A; }} int f() {{ return switch (get()) {ARMS}; }} }}");
    let own = uses("p/U.java", U, &format!("package p;\n\n{own}\n"));
    let chain = "static K get() { return A; } K next() { return B; }";
    no_finding(vec![
        ("a bare call", vec![k(), own]),
        ("a qualified type", vec![k(), u_on("p.K.get()")]),
        ("type arguments", vec![k(), u_on("K.<String>get()")]),
        ("a chain", vec![k_with(chain), u_on("K.get().next()")]),
        ("this", vec![k(), u_on("this.get()")]),
    ]);
}

#[test]
fn a_break_the_merge_did_not_cause_is_not_reported() {
    let both = |path, base: &str, text: &str| file(path, base, text, text);
    let used = || uses("p/U.java", U, USED);
    let only_a = replaced(USED, "case B -> 2; ", "");
    let v = replaced(&only_a, "class U", "class V");
    let whole_v = replaced(USED, "class U", "class V");
    no_finding(vec![
        ("one side did both", vec![k(), grows("p/U.java", U, USED)]),
        ("the other side did both", vec![uses("p/K.java", K, K2), used()]),
        ("both added the constant", vec![both("p/K.java", K, K2), used()]),
        ("both added the switch", vec![k(), both("p/U.java", U, USED)]),
        ("no constant", vec![same("p/K.java", K), used()]),
        ("an old switch", vec![k(), same("p/U.java", USED)]),
        ("incomplete on its side", vec![k(), uses("p/U.java", U, &only_a)]),
        (
            "incomplete on the first side",
            vec![k(), used(), grows("p/V.java", "", &whole_v)],
        ),
        ("incomplete in base", vec![k(), used(), same("p/V.java", &v)]),
    ]);
}
