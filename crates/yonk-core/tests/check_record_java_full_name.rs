//! A Java record of a named package whose number of components one side changes,
//! and a `new p.A(..)`, with its full name and the old number of arguments, that
//! the other side adds (bead yonk-1lp83.343).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const A: &str = "package p;\n\npublic record A(int x) {\n}\n";
const A2: &str = "package p;\n\npublic record A(int x, int y) {\n}\n";
const B: &str = "class B {\n    int z() {\n        return 0;\n    }\n}\n";
const NEW: &str = "    Object g() {\n        return new p.A(1);\n    }";
const USED: &str = "a call of `new p.A(..)` with 1 argument";

fn file(path: &'static str, base: &str, change: &str, usage: &str) -> File {
    File {
        path,
        base: base.into(),
        change: change.into(),
        usage: usage.into(),
    }
}

fn a() -> File {
    file("p/A.java", A, A2, A)
}

/// The class `B`, with these members after its own.
fn with(members: &str) -> String {
    B.replace("    }\n}\n", &format!("    }}\n\n{members}\n}}\n"))
}

/// `B.java`, where the other side adds these members.
fn b(members: &str) -> File {
    user("B.java", "", &with(members))
}

/// The file at `path` that starts with `head`, where the other side turns the
/// class `B` into `text`.
fn user(path: &'static str, head: &str, text: &str) -> File {
    let base = format!("{head}{B}");
    file(path, &base, &base, &format!("{head}{text}"))
}

/// `B.java`, to which the other side gives this text.
fn text(text: &str) -> File {
    file("B.java", B, B, text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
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

/// One finding, at `path`: theirs changed the record from 1 to 2 components.
fn assert_at(name: &str, files: &[File], path: &str, used: &str, places: &str) {
    let message = format!("theirs changed the record `A` from 1 to 2 components, but ours added {used} in {places}");
    let want = (path, FindingKind::BrokenReference, "A", message.as_str());
    assert_all(name, files, &[want]);
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_all(name, &files, &[]);
    }
}

#[test]
fn the_beads_case_is_reported_in_both_side_orders() {
    let usage = "class B {\n    int z() {\n        return 0;\n    }\n\n    Object g() {\n        return new p.A(1);\n    }\n}\n";
    assert_eq!(b(NEW).usage, usage);
    assert_at("bead", &[a(), b(NEW)], "B.java", USED, "`B` (line 7)");
    assert_at("other file first", &[b(NEW), a()], "B.java", USED, "`B` (line 7)");
}

#[test]
fn every_form_of_the_name_is_reported() {
    let generic = |components: &str| format!("package p;\n\npublic record A<T>({components}) {{\n}}\n");
    let (old, new) = (generic("T x"), generic("T x, int y"));
    let generic = file("p/A.java", &old, &new, &old);
    for used in ["new p.A<>(1)", "new p.A<Integer>(1)"] {
        let b = b(&NEW.replace("new p.A(1)", used));
        assert_at(used, &[generic.clone(), b], "B.java", USED, "`B` (line 7)");
    }
    let deep = |text: &str| text.replace("package p;", "package a.b;");
    let deep = file("a/b/A.java", &deep(A), &deep(A2), &deep(A));
    // Only the first part of the package can be hidden by a variable.
    let members = NEW.replace("p.A", "a.b.A").replace("g()", "g(int b)");
    let used = "a call of `new a.b.A(..)` with 1 argument";
    assert_at("a.b", &[deep, b(&members)], "B.java", used, "`B` (line 7)");
}

#[test]
fn a_removed_component_is_reported() {
    let message = "theirs changed the record `A` from 2 to 1 component, but ours added a call of `new p.A(..)` with 2 arguments in `B` (line 7)";
    let want = ("B.java", FindingKind::BrokenReference, "A", message);
    let files = [file("p/A.java", A2, A, A2), b(&NEW.replace("(1)", "(1, 2)"))];
    assert_all("removed", &files, &[want]);
}

#[test]
fn a_user_in_any_package_is_reported() {
    let q = user("q/B.java", "package q;\n\n", &with(NEW));
    assert_at("q", &[a(), q], "q/B.java", USED, "`B` (line 9)");
    let p = user("p/B.java", "package p;\n\n", &with(NEW));
    assert_at("p", &[a(), p.clone()], "p/B.java", USED, "`B` (line 9)");
    let hidden = |text: &str| text.replace("public ", "");
    let hidden = file("p/A.java", &hidden(A), &hidden(A2), &hidden(A));
    assert_at("not public, in p", &[hidden, p], "p/B.java", USED, "`B` (line 9)");
}

#[test]
fn a_user_in_the_records_own_file_is_reported() {
    let base = format!("{A}\n{B}");
    let f = file("p/A.java", &base, &base.replace("int x)", "int x, int y)"), &format!("{A}\n{}", with(NEW)));
    assert_at("own file", &[f], "p/A.java", USED, "`B` (line 12)");
}

/// The simple name doesn't matter.
#[test]
fn another_type_of_that_name_does_not_hide_the_record() {
    let other = same("q/A.java", "package q;\n\npublic class A {\n}\n");
    let importing = user("B.java", "import q.A;\n\n", &with(NEW));
    assert_at("imported", &[a(), other, importing], "B.java", USED, "`B` (line 9)");
    let nested = with(&format!("{NEW}\n\n    static class A {{\n    }}"));
    assert_at("nested", &[a(), text(&nested)], "B.java", USED, "`B` (line 7)");
}

/// `arity.rs` reports the simple name: one finding, not two.
#[test]
fn the_simple_name_in_a_package_gives_one_finding() {
    let user = user("p/B.java", "package p;\n\n", &with(&NEW.replace("p.A", "A")));
    let want = "theirs changed `A` to take 2 arguments, but ours added 1 call with 1 argument that the merge kept";
    let want = ("p/B.java", FindingKind::ArityMismatch, "A", want);
    assert_all("simple", &[a(), user], &[want]);
}

#[test]
fn a_record_with_another_constructor_that_fits_is_quiet() {
    let with = |member: &str| {
        let change = A2.replace("{\n}", &format!("{{\n    {member}\n}}"));
        vec![file("p/A.java", A, &change, A), b(NEW)]
    };
    no_finding(vec![
        ("same number", with("public A(int x) { this(x, 0); }")),
        ("another type", with("public A(String x) { this(0, 0); }")),
        ("varargs", with("public A(int... x) { this(0, 0); }")),
        ("Lombok", with("@lombok.NoArgsConstructor static class C {}")),
    ]);
    // One with another number does not help.
    let files = with("public A() { this(0, 0); }");
    assert_at("no arguments", &files, "B.java", USED, "`B` (line 7)");
}

#[test]
fn a_p_that_is_a_variable_or_a_type_is_quiet() {
    let more = |member: &str| vec![a(), b(&format!("{NEW}\n\n    {member}"))];
    let class = "class p {\n    static class A {\n        A(int x) {}\n    }\n}\n";
    no_finding(vec![
        ("parameter", vec![a(), b(&NEW.replace("g()", "g(B p)"))]),
        ("local", vec![a(), b(&NEW.replace("return", "int p = 0;\n        return"))]),
        ("field", more("int p;")),
        ("nested class", more(class)),
        ("class in the file", vec![a(), text(&format!("{}\n{class}", with(NEW)))]),
        ("class in another file", vec![a(), b(NEW), same("p.java", class)]),
        ("type parameter", vec![a(), text(&with(NEW).replace("class B", "class B<p>"))]),
        ("import", vec![a(), user("B.java", "import q.p;\n\n", &with(NEW))]),
    ]);
}

/// The merge breaks nothing: it was broken before, or one side did both.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let stale = |used: &str| {
        let d = with(&NEW.replace("p.A", used)).replace("class B", "class D");
        file("p/D.java", "package p;\n", &format!("package p;\n\n{d}"), "package p;\n")
    };
    let usage = b(NEW).usage;
    let changed = || file("C.java", "class C {}\n", "class C {}\n", "class C { p.A a; }\n");
    let private = A.replace("public ", "");
    let q = || user("q/B.java", "package q;\n\n", &with(NEW));
    no_finding(vec![
        ("a stale full name", vec![a(), b(NEW), stale("p.A")]),
        ("a stale simple name", vec![a(), b(NEW), stale("A")]),
        ("in base", vec![a(), same("B.java", &usage), changed()]),
        ("both on one side", vec![a(), file("B.java", B, &usage, B), changed()]),
        ("both change the number", vec![file("p/A.java", A, A2, A2), b(NEW)]),
        ("not public before", vec![file("p/A.java", &private, A2, &private), q()]),
    ]);
}

#[test]
fn another_form_is_quiet() {
    let used = |new: &str| vec![a(), b(&NEW.replace("new p.A(1)", new))];
    no_finding(vec![
        ("the new number", used("new p.A(1, 2)")),
        ("another package", used("new q.A(1)")),
        ("a longer package", used("new q.p.A(1)")),
        ("a subclass", used("new p.A(1) {}")),
        ("a member of an object", used("new B().new A(1)")),
    ]);
    // Nor is another package's record the one of the default package.
    let bare = |text: &str| text.replace("package p;\n\n", "");
    let bare = file("A.java", &bare(A), &bare(A2), &bare(A));
    no_finding(vec![("default package", vec![bare, b(NEW)])]);
}

#[test]
fn a_use_that_is_not_certain_to_be_the_record_is_quiet() {
    let private = |text: &str| text.replace("public ", "");
    let private = file("p/A.java", &private(A), &private(A2), &private(A));
    let upper = |text: &str| text.replace("package p;", "package P;");
    let upper = file("P/A.java", &upper(A), &upper(A2), &upper(A));
    no_finding(vec![
        ("not public", vec![private, user("q/B.java", "package q;\n\n", &with(NEW))]),
        ("another source tree", vec![
            File { path: "x/p/A.java", ..a() },
            File { path: "y/B.java", ..b(NEW) },
        ]),
        ("two of that name", vec![a(), b(NEW), same("x/p/A.java", A)]),
        (".* import", vec![a(), user("B.java", "import q.*;\n\n", &with(NEW))]),
        ("unseen supertype", vec![a(), text(&with(NEW).replace("class B", "class B extends Unseen"))]),
        ("uppercase package", vec![upper, b(&NEW.replace("p.A", "P.A"))]),
    ]);
}

/// An unreadable file may already hold a broken use.
#[test]
fn a_syntax_error_in_another_java_file_is_quiet() {
    let with = |text: &str| {
        let files = [a(), b(NEW), same("C.java", text)];
        let merged: Vec<String> = files.iter().map(|f| merged("other file", f)).collect();
        [MergeSide::Ours, MergeSide::Theirs].map(|side| findings(&files, &merged, side).len())
    };
    assert_eq!(with("class C {\n    p.A a;\n}\n"), [1, 1], "readable");
    assert_eq!(with("class C {\n    p.A a;\n    void (\n"), [0, 0], "no package");
    assert_eq!(with("package q;\n\nclass C {\n    p.A a;\n    void (\n"), [0, 0], "package");
}
