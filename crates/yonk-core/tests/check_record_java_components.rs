//! A Java record whose number of components one side changes, and a `new A(..)`
//! or a record pattern `A(..)` with the old number that the other side adds
//! (bead yonk-1lp83.199).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// record and on the side that uses it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    change: String,
    usage: String,
}

/// The cases of the bead.
const A: &str = "record A(int x) {}\n";
const A2: &str = "record A(int x, int y) {}\n";
const B: &str = "class B {}\n";
const NEW: &str = "    A u() { return new A(1); }";
const PATTERN: &str = "    int u(Object o) { return o instanceof A(int x) ? x : 0; }";
const NEW_USE: &str = "a call of `new A(..)` with 1 argument";
const PATTERN_USE: &str = "a record pattern `A(..)` with 1 component";

fn file(path: &'static str, base: &str, change: &str, usage: &str) -> File {
    File {
        path,
        base: base.into(),
        change: change.into(),
        usage: usage.into(),
    }
}

fn a() -> File {
    file("A.java", A, A2, A)
}

/// An `A.java` that has this text, where `A(int x)` gets a second component.
fn record(text: &str) -> File {
    assert!(text.contains("record A(int x)"), "{text}");
    let change = text.replacen("record A(int x)", "record A(int x, int y)", 1);
    file("A.java", text, &change, text)
}

/// `B.java`, where the other side adds these members.
fn b(members: &str) -> File {
    user(&format!("class B {{\n{members}\n}}\n"))
}

/// `B.java`, to which the other side gives this text.
fn user(text: &str) -> File {
    file("B.java", B, B, text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// The file in the package `p`.
fn packaged(f: File) -> File {
    let p = |text: &str| format!("package p;\n\n{text}");
    file(f.path, &p(&f.base), &p(&f.change), &p(&f.usage))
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
    let text = merge(&f.change, &f.usage);
    assert_eq!(text, merge(&f.usage, &f.change), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.change, &f.usage),
        MergeSide::Theirs => (&f.usage, &f.change),
    }
}

/// All findings when `side` changes the record.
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

/// `message`, written for theirs, when `side` changes the record.
fn from_side(message: &str, side: MergeSide) -> String {
    match side {
        MergeSide::Theirs => message.to_string(),
        MergeSide::Ours => message
            .replace("theirs ", "OURS ")
            .replace("ours added", "theirs added")
            .replace("OURS", "ours"),
    }
}

/// Check git's merged text in both side orders: exactly these findings, each
/// a path, a kind, a symbol and the message when theirs changes the record.
fn assert_all(name: &str, files: &[File], want: &[(&str, FindingKind, &str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.change, &f.usage, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, kind, symbol, message)| Finding {
                path: Some(path.to_string()),
                kind: *kind,
                symbol: symbol.to_string(),
                side: Some(side),
                message: from_side(message, side),
            })
            .collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// One finding, in `B.java`: theirs changed the record from 1 to 2 components.
fn assert_b(name: &str, files: &[File], used: &str, places: &str) {
    let message = message("A", used, places);
    let want = ("B.java", FindingKind::BrokenReference, "A", message.as_str());
    assert_all(name, files, &[want]);
}

fn message(record: &str, used: &str, places: &str) -> String {
    format!("theirs changed the record `{record}` from 1 to 2 components, but ours added {used} in {places}")
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_all(name, &files, &[]);
    }
}

/// `name`, once with a `new` and once with a pattern in `B`.
fn both_uses(files: impl Fn(&str) -> Vec<File>) {
    no_finding(vec![("new", files(NEW)), ("pattern", files(PATTERN))]);
}

#[test]
fn the_beads_cases_are_reported_in_both_side_orders() {
    assert_b("new", &[a(), b(NEW)], NEW_USE, "`B` (line 2)");
    assert_b("pattern", &[a(), b(PATTERN)], PATTERN_USE, "`B` (line 2)");
    assert_b("other file first", &[b(NEW), a()], NEW_USE, "`B` (line 2)");
}

#[test]
fn every_form_of_a_use_is_reported() {
    let switch = "    int u(Object o) { return switch (o) { case A(int x) -> x; default -> 0; }; }";
    assert_b("case", &[a(), b(switch)], PATTERN_USE, "`B` (line 2)");
    let nested = "    record W(A a) {}\n    boolean u(Object o) { return o instanceof W(A(int x)); }";
    assert_b("nested", &[a(), b(nested)], PATTERN_USE, "`B` (line 3)");
    let var = PATTERN.replace("int x)", "var x)");
    assert_b("var", &[a(), b(&var)], PATTERN_USE, "`B` (line 2)");
    let comments = NEW.replace("(1)", "(/* x */ 1)");
    assert_b("comment", &[a(), b(&comments)], NEW_USE, "`B` (line 2)");
    let two = format!("{NEW}\n    A v() {{ return new A(2); }}");
    assert_b("two", &[a(), b(&two)], NEW_USE, "`B` (lines 2, 3)");

    let generic = file(
        "A.java",
        "record A<T>(T x) {}\n",
        "record A<T>(T x, int y) {}\n",
        "record A<T>(T x) {}\n",
    );
    let new = "    A<String> u() { return new A<>(\"\"); }";
    assert_b("diamond", &[generic.clone(), b(new)], NEW_USE, "`B` (line 2)");
    let pattern = "    boolean u(Object o) { return o instanceof A<?>(var x); }";
    assert_b("generic pattern", &[generic, b(pattern)], PATTERN_USE, "`B` (line 2)");
}

#[test]
fn new_and_a_pattern_are_two_findings() {
    let (new, pattern) = (
        message("A", NEW_USE, "`B` (line 2)"),
        message("A", PATTERN_USE, "`B` (line 3)"),
    );
    let kind = FindingKind::BrokenReference;
    let both = b(&format!("{NEW}\n{PATTERN}"));
    let want = [("B.java", kind, "A", new.as_str()), ("B.java", kind, "A", pattern.as_str())];
    assert_all("both", &[a(), both], &want);
}

#[test]
fn a_removed_component_is_reported() {
    let removed = file("A.java", A2, A, A2);
    let want = |used: &str| {
        format!("theirs changed the record `A` from 2 to 1 component, but ours added {used} in `B` (line 2)")
    };
    for (members, used) in [
        (NEW.replace("(1)", "(1, 2)"), "a call of `new A(..)` with 2 arguments"),
        (PATTERN.replace("(int x)", "(int x, int y)"), "a record pattern `A(..)` with 2 components"),
    ] {
        let want = want(used);
        let want = ("B.java", FindingKind::BrokenReference, "A", want.as_str());
        assert_all(used, &[removed.clone(), b(&members)], &[want]);
    }
}

#[test]
fn records_with_members_are_followed() {
    for (name, text) in [
        ("compact constructor", "record A(int x) {\n    A {\n    }\n}\n"),
        ("another number", "record A(int x) {\n    A() { this(1); }\n}\n"),
        ("interface", "record A(int x) implements java.util.function.IntSupplier {\n    public int getAsInt() { return 1; }\n}\n"),
    ] {
        // `this(1)` is stale as well: the changing side fixes it.
        let mut changed = record(text);
        changed.change = changed.change.replace("this(1)", "this(1, 2)");
        assert_b(name, &[changed.clone(), b(NEW)], NEW_USE, "`B` (line 2)");
        assert_b(name, &[changed, b(PATTERN)], PATTERN_USE, "`B` (line 2)");
    }
}

/// `arity.rs` reports the `new` there: one finding, not two.
#[test]
fn a_named_package_gives_one_finding() {
    let files = [packaged(a()), packaged(b(PATTERN))];
    assert_b("pattern", &files, PATTERN_USE, "`B` (line 4)");
    let imported = File {
        path: "q/B.java",
        ..user(&format!("package q;\n\nimport p.A;\n\nclass B {{\n{PATTERN}\n}}\n"))
    };
    let public = File {
        path: "p/A.java",
        ..packaged(record("public record A(int x) {}\n"))
    };
    let want = message("A", PATTERN_USE, "`B` (line 6)");
    let want = ("q/B.java", FindingKind::BrokenReference, "A", want.as_str());
    assert_all("imported", &[public, imported], &[want]);

    let files = [packaged(a()), packaged(b(NEW))];
    assert_all("new", &files, &[("B.java", FindingKind::ArityMismatch, "A", ARITY)]);
}

const ARITY: &str = "theirs changed `A` to take 2 arguments, but ours added 1 call with 1 argument that the merge kept";

/// As the merge driver checks one file.
#[test]
fn a_record_and_its_user_in_one_file() {
    let base = format!("{A}\nclass P {{\n    int p;\n}}\n\nclass B {{\n}}\n");
    for (members, kind, want) in [
        (PATTERN, FindingKind::BrokenReference, message("A", PATTERN_USE, "`B` (line 8)")),
        (NEW, FindingKind::ArityMismatch, ARITY.to_string()),
    ] {
        let usage = base.replace("class B {\n", &format!("class B {{\n{members}\n"));
        let f = file("A.java", &base, &base.replace(A, A2), &usage);
        let text = merged("one file", &f);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (ours, theirs) = sides(&f, side);
            let want = Finding {
                path: None,
                kind,
                symbol: "A".into(),
                side: Some(side),
                message: from_side(&want, side),
            };
            assert_eq!(check(java(), &base, ours, theirs, &text), [want], "{side:?}");
        }
        assert_all("with a path", &[f], &[("A.java", kind, "A", &want)]);
    }
}

/// The check of the accessors now follows the default package too.
#[test]
fn an_accessor_call_in_the_default_package_is_reported() {
    let renamed = file("A.java", A, "record A(int z) {}\n", A);
    let want = "theirs renamed or removed the component `x` of the record `A`, but ours added a call of `x()` in `B` (line 2)";
    let call = b("    int u(A a) { return a.x(); }");
    let want = ("B.java", FindingKind::BrokenReference, "x", want);
    assert_all("accessor", &[renamed, call], &[want]);
}

#[test]
fn a_record_with_another_constructor_of_that_many_parameters_is_quiet() {
    // The changing side keeps `new A(1)` working.
    let with = |constructor: &str| {
        let change = format!("record A(int x, int y) {{\n    {constructor}\n}}\n");
        vec![file("A.java", A, &change, A), b(NEW)]
    };
    no_finding(vec![
        ("same number", with("A(int x) { this(x, 0); }")),
        ("another type", with("A(String x) { this(0, 0); }")),
        ("varargs", with("A(int... x) { this(0, 0); }")),
        ("Lombok", with("@lombok.NoArgsConstructor static class C {}")),
    ]);
    let files = with("A(int x) { this(x, 0); }");
    let files = [files[0].clone(), b(PATTERN)];
    assert_b("a pattern needs all", &files, PATTERN_USE, "`B` (line 2)");
}

#[test]
fn a_nested_record_of_the_same_name_is_quiet() {
    both_uses(|used| vec![a(), b(&format!("    record A(int x) {{}}\n{used}"))]);
    // In another file: not certain which one is meant.
    both_uses(|used| vec![a(), same("C.java", "class C {\n    record A(int x) {}\n}\n"), b(used)]);
}

#[test]
fn a_file_that_imports_another_type_of_that_name_is_quiet() {
    let importing = |used: &str| format!("import q.A;\n\nclass B {{\n{used}\n}}\n");
    both_uses(|used| vec![a(), user(&importing(used))]);
    both_uses(|used| {
        let text = format!("package p;\n\n{}", importing(used));
        vec![packaged(a()), file("B.java", "package p;\n", "package p;\n", &text)]
    });
}

#[test]
fn a_use_that_is_not_certain_to_be_the_record_is_quiet() {
    both_uses(|used| vec![a(), user(&format!("class B<A> {{\n{used}\n}}\n"))]);
    both_uses(|used| vec![a(), user(&format!("class B extends Unseen {{\n{used}\n}}\n"))]);
    both_uses(|used| vec![a(), user(&format!("package q;\n\nclass B {{\n{used}\n}}\n"))]);
    both_uses(|used| {
        let (a, b) = (a(), b(used));
        vec![File { path: "x/A.java", ..a }, File { path: "y/B.java", ..b }]
    });
    let varargs = file("A.java", "record A(int... x) {}\n", "record A(int y, int... x) {}\n", "record A(int... x) {}\n");
    no_finding(vec![
        ("varargs", vec![varargs, b(NEW)]),
        ("member of an object", vec![a(), b("    Object u(B o) { return o.new A(1); }")]),
        ("qualified", vec![a(), b("    Object u() { return new q.A(1); }")]),
    ]);
}

/// An unreadable file may declare another `A` or already hold a broken use.
/// Without a `package` it is known by the name of the record.
#[test]
fn a_syntax_error_in_another_java_file_is_quiet() {
    let with = |used: &str, text: &str| {
        let files = [a(), b(used), same("C.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged("other file", f)).collect();
        [MergeSide::Ours, MergeSide::Theirs].map(|side| findings(&files, &merged, side).len())
    };
    for used in [NEW, PATTERN] {
        assert_eq!(with(used, "class C {\n    A a;\n}\n"), [1, 1], "readable");
        assert_eq!(with(used, "class C {\n    A a;\n    void (\n"), [0, 0], "broken");
        assert_eq!(with(used, "package p;\n\nclass C {\n    void (\n"), [0, 0], "package");
    }
}

/// The merge breaks nothing: it was broken before, or the use fits.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let changed = || file("C.java", "class C {}\n", "class C {}\n", "class C { A a; }\n");
    for used in [NEW, PATTERN] {
        let text = b(used).usage;
        let stale = text.replace("class B", "class D");
        let inside = format!("record A(int x, int y) {{\n{}\n}}\n", used.replace("    ", "    static "));
        let three = "record A(int x, int y, int z) {}\n";
        no_finding(vec![
            ("both on one side", vec![a(), file("B.java", B, &text, B), changed()]),
            ("the use was there before", vec![a(), same("B.java", &text), changed()]),
            ("a stale use on the changing side", vec![a(), b(used), file("D.java", "", &stale, "")]),
            ("a stale use in the record", vec![file("A.java", A, &inside, A), b(used)]),
            ("both change the number", vec![file("A.java", A, A2, A2), b(used)]),
            ("changed before", vec![same("A.java", A2), b(used)]),
            ("the number stays", vec![file("A.java", A, "record A(int z) {}\n", A), b(used)]),
            ("another number", vec![file("A.java", A2, three, A2), b(used)]),
            ("a class", vec![
                file("A.java", "class A {\n    A(int x) {}\n}\n", "record A(int x, int y) {}\n", "class A {\n    A(int x) {}\n}\n"),
                b(used),
            ]),
        ]);
    }
}

/// Uses that fit the new record.
#[test]
fn a_use_with_the_new_number_is_quiet() {
    no_finding(vec![
        ("new", vec![a(), b(&NEW.replace("(1)", "(1, 2)"))]),
        ("pattern", vec![a(), b(&PATTERN.replace("(int x)", "(int x, int y)"))]),
        ("type pattern", vec![a(), b("    boolean u(Object o) { return o instanceof A a; }")]),
    ]);
}
