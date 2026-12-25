//! A static Java member one side makes private or package-private, and a single
//! static import of it that the other side adds (bead yonk-1lp83.183).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that narrows the
/// member and on the side that uses it.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    narrow: String,
    usage: String,
}

/// The case of the bead.
const K: &str = "package p;

public class K {
    public static int run() {
        return 1;
    }
}
";
const RUN: &str = "public static int run()";
const U: &str = "package q;

public class U {
}
";
const MESSAGE: &str = "theirs made `K.run` package-private, but ours added `import static p.K.run`";

fn file(path: &'static str, base: &str, narrow: &str, usage: &str) -> File {
    File {
        path,
        base: base.into(),
        narrow: narrow.into(),
        usage: usage.into(),
    }
}

/// `text`, with `from` replaced by `to` on the narrowing side.
fn narrowed(path: &'static str, text: &str, from: &str, to: &str) -> File {
    assert_eq!(text.matches(from).count(), 1, "{from} in\n{text}");
    file(path, text, &text.replacen(from, to, 1), text)
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// `K.java` from `text`, whose `run()` one side makes package-private.
fn k_from(text: &str) -> File {
    narrowed("p/K.java", text, RUN, "static int run()")
}

fn k() -> File {
    k_from(K)
}

fn k_private() -> File {
    narrowed("p/K.java", K, RUN, "private static int run()")
}

/// `K` with these members in front.
fn with(members: &str) -> String {
    K.replacen("    public", &format!("    {members}\n\n    public"), 1)
}

/// The class `U` of `package`, to which the other side adds an import and
/// members.
fn user(path: &'static str, package: &str, import: &str, members: &str) -> File {
    let base = U.replace("package q", &format!("package {package}"));
    let usage = base
        .replace(";\n", &format!(";\n\nimport {import};\n"))
        .replace("}\n", &format!("{members}}}\n"));
    file(path, &base, &base, &usage)
}

fn u(import: &str) -> File {
    user("q/U.java", "q", import, "")
}

/// The bead's `U.java`.
fn bead() -> File {
    user("q/U.java", "q", "static p.K.run", "    int u = run();\n")
}

fn assert_reported(name: &str, files: &[File], message: &str) {
    assert_found(name, files, &[("q/U.java", "run", message)]);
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
    let text = merge(&f.narrow, &f.usage);
    assert_eq!(text, merge(&f.usage, &f.narrow), "{name}");
    text
}

fn sides(f: &File, side: MergeSide) -> (&str, &str) {
    match side {
        MergeSide::Ours => (&f.narrow, &f.usage),
        MergeSide::Theirs => (&f.usage, &f.narrow),
    }
}

/// All findings when `side` narrows the member.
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

/// Check git's merged text in both side orders: exactly these findings, each
/// a path, a symbol and the message when theirs narrows the member.
fn assert_found(name: &str, files: &[File], want: &[(&str, &str, &str)]) {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        for src in [&f.base, &f.narrow, &f.usage, m] {
            let parsed = parse_entities(java(), src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = want
            .iter()
            .map(|(path, symbol, message)| Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(side),
                message: from_side(message, side),
            })
            .collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// `message`, written for theirs, when `side` narrows the member.
fn from_side(message: &str, side: MergeSide) -> String {
    match side {
        MergeSide::Theirs => message.to_string(),
        MergeSide::Ours => message
            .replace("theirs made", "OURS made")
            .replace("ours added", "theirs added")
            .replace("OURS", "ours"),
    }
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        assert_found(name, &files, &[]);
    }
}

/// Every version has both lines, each narrowed in place.
fn both_narrowed(text: &str) -> File {
    file("p/K.java", text, &text.replace("public static", "static"), text)
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_reported("bead", &[k(), bead()], MESSAGE);
    assert_reported("other file first", &[bead(), k()], MESSAGE);
    assert_reported("no call", &[k(), u("static p.K.run")], MESSAGE);
}

#[test]
fn a_private_member_is_reported_from_any_package() {
    let message = MESSAGE.replace("package-private", "private");
    assert_reported("other package", &[k_private(), bead()], &message);
    let same = user("p/U.java", "p", "static p.K.run", "");
    assert_found("same package", &[k_private(), same], &[("p/U.java", "run", &message)]);
}

#[test]
fn fields_and_nested_types_are_followed() {
    let field = K.replace("run() {\n        return 1;\n    }", "run = 1;");
    let field = narrowed("p/K.java", &field, "public static", "static");
    assert_reported("field", &[field, bead_field()], MESSAGE);
    let nested = "package p;\n\npublic class K {\n    public static class I {\n        public static int run() {\n            return 1;\n        }\n    }\n}\n";
    let message = MESSAGE.replace("K.run", "K.I.run");
    assert_reported("nested", &[k_from(nested), u("static p.K.I.run")], &message);
}

fn bead_field() -> File {
    user("q/U.java", "q", "static p.K.run", "    int u = run;\n")
}

#[test]
fn a_test_tree_sees_the_main_tree() {
    let mut k = k();
    k.path = "src/main/java/p/K.java";
    let path = "src/test/java/q/U.java";
    let test = user(path, "q", "static p.K.run", "");
    assert_found("test", &[k, test], &[(path, "run", MESSAGE)]);
}

#[test]
fn an_import_and_other_uses_are_one_finding() {
    let import = "static p.K.run;\nimport p.K";
    for (name, member, what) in [
        ("call", "int a = K.run();", "a call of it"),
        ("reference", "java.util.function.IntSupplier a = K::run;", "a method reference to it"),
    ] {
        let user = user("q/U.java", "q", import, &format!("    {member}\n"));
        assert_reported(name, &[k(), user], &format!("{MESSAGE} and {what} in `U`"));
    }
}

#[test]
fn members_of_the_name_that_are_all_out_of_reach_are_one_finding() {
    let overload = with("public static void run(int a) {\n    }");
    assert_reported("overloads", &[both_narrowed(&overload), bead()], MESSAGE);
    let field = with("public static int run = 2;");
    assert_reported("field", &[both_narrowed(&field), bead()], MESSAGE);
    // Only the field could be imported from `q`.
    let seen = field.replace(RUN, "protected static int run()");
    let hidden = seen
        .replace("public static int run =", "static int run =")
        .replace("protected static", "static");
    let k = file("p/K.java", &seen, &hidden, &seen);
    assert_reported("a wider field", &[k, bead_field()], MESSAGE);
    let private = with("private static void run(int a) {\n    }");
    assert_reported("private overload", &[k_from(&private), bead()], MESSAGE);
}

#[test]
fn another_visible_member_of_the_name_is_quiet() {
    let k = |member: &str| vec![k_from(&with(member)), u("static p.K.run")];
    let constant = K
        .replace("class", "enum")
        .replacen("    public", "    run;\n\n    public", 1);
    let anchored = K.replace("    }\n}", "    }\n\n    int a;\n\n    int b;\n}");
    let mut added = k_from(&anchored);
    added.usage = anchored.replace("    int b;\n", "    int b;\n\n    public static int run;\n");
    let private = with("static void run(int a) {\n    }");
    let private = narrowed("p/K.java", &private, RUN, "private static int run()");
    no_finding(vec![
        ("overload", k("public static void run(int a) {\n    }")),
        ("protected overload", k("protected static void run(int a) {\n    }")),
        ("instance overload", k("public void run(int a) {\n    }")),
        ("field", k("public static int run;")),
        ("type", k("public static class run {\n    }")),
        ("enum constant", vec![k_from(&constant), u("static p.K.run")]),
        ("added by the using side", vec![added, bead()]),
        (
            "package-private overload, same package",
            vec![private, user("p/U.java", "p", "static p.K.run", "")],
        ),
    ]);
}

/// The import still brings the `values()` or `valueOf(String)` of the enum.
#[test]
fn a_field_named_like_an_implicit_enum_method_is_quiet() {
    let k = |head: &str, member: &str, to: &str| {
        let text = format!("package p;\n\npublic {head}\n    public static final {member};\n}}\n");
        narrowed("p/K.java", &text, "public static final", to)
    };
    let values = "K[] values = values()";
    let value_of = "K valueOf = valueOf(\"A\")";
    let calls_values = || user("q/U.java", "q", "static p.K.values", "    int u = values().length;\n");
    let calls_value_of =
        || user("q/U.java", "q", "static p.K.valueOf", "    Object u = valueOf(\"A\");\n");
    let head = "enum K {\n    A, B;\n";
    for to in ["private static final", "static final"] {
        no_finding(vec![
            ("values", vec![k(head, values, to), calls_values()]),
            ("valueOf", vec![k(head, value_of, to), calls_value_of()]),
        ]);
    }
    // Any other name, and any other type, has no such method.
    let private = "private static final";
    let message = |name: &str| {
        MESSAGE.replace("K.run", &format!("K.{name}")).replace("package-private", "private")
    };
    for (head, name) in [
        (head, "all"),
        ("class K {", "values"),
        ("class K {", "valueOf"),
        ("record K(int a) {", "values"),
    ] {
        let user = u(&format!("static p.K.{name}"));
        let files = [k(head, &format!("int {name} = 1"), private), user];
        assert_found(head, &files, &[("q/U.java", name, &message(name))]);
    }
}

#[test]
fn a_static_import_of_everything_is_quiet() {
    let call = user("q/U.java", "q", "static p.K.*", "    int u = run();\n");
    no_finding(vec![
        ("no call", vec![k(), u("static p.K.*")]),
        ("call", vec![k(), call]),
    ]);
}

#[test]
fn a_supertype_is_quiet() {
    let k = |head: &str| vec![k_from(&K.replace("class K", head)), bead()];
    no_finding(vec![
        ("class", k("class K extends A")),
        ("interface", k("class K implements A")),
    ]);
}

#[test]
fn package_private_is_quiet_in_the_same_package() {
    let same = user("p/U.java", "p", "static p.K.run", "    int u = run();\n");
    no_finding(vec![("same package", vec![k(), same])]);
}

#[test]
fn what_cannot_be_read_with_certainty_is_quiet() {
    let instance = K.replace("static ", "");
    let instance = narrowed("p/K.java", &instance, "public int", "int");
    let mut elsewhere = k();
    elsewhere.path = "other/p/K.java";
    let hidden = K.replace("public class", "class");
    let outer = "package p;\n\nclass K {\n    public static class I {\n        public static int run() {\n            return 1;\n        }\n    }\n}\n";
    let lombok = K.replace(
        "public class",
        "@lombok.RequiredArgsConstructor(staticName = \"run\")\npublic class",
    );
    no_finding(vec![
        ("two types p.K", vec![k(), same("p/Other.java", "package p;\n\nclass K {\n}\n"), bead()]),
        ("another source tree", vec![elsewhere, bead()]),
        ("instance method", vec![instance, u("static p.K.run")]),
        ("another package", vec![k(), u("static r.K.run")]),
        ("another member", vec![k(), u("static p.K.other")]),
        ("not static", vec![k(), u("p.K.run")]),
        ("package-private type", vec![k_from(&hidden), bead()]),
        ("package-private outer type", vec![k_from(outer), u("static p.K.I.run")]),
        ("Lombok factory", vec![k_from(&lombok), bead()]),
    ]);
}

/// A type `K` of another package is another type.
#[test]
fn a_type_of_that_name_in_another_package_does_not_matter() {
    let other = same("r/K.java", "package r;\n\npublic class K {\n}\n");
    assert_reported("r.K", &[k(), other, bead()], MESSAGE);
}

#[test]
fn a_java_file_with_a_syntax_error_is_quiet() {
    let files = [k(), bead(), same("p/Bad.java", "package p;\n\nclass Bad { void ( }\n")];
    let merged: Vec<String> = files.iter().map(|f| merged("syntax error", f)).collect();
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}

/// The merge breaks nothing: one side did both, or it was broken before.
#[test]
fn what_the_merge_did_not_break_is_quiet() {
    let p = || file("p/P.java", "class P {}\n", "class P {}\n", "class P { int a; }\n");
    let used = bead().usage;
    let package = K.replace(RUN, "static int run()");
    let both = file("q/U.java", U, &used, U);
    let broken = file("q/A.java", "", &used.replace("class U", "class A"), "");
    no_finding(vec![
        ("both on one side", vec![k(), both.clone(), p()]),
        ("one side only", vec![k(), both]),
        ("only imported", vec![same("p/K.java", K), bead()]),
        ("imported before", vec![k(), same("q/U.java", &used), p()]),
        ("package-private before", vec![same("p/K.java", &package), bead()]),
        ("both narrow", vec![file("p/K.java", K, &package, &package), bead()]),
        ("the narrowing side has a broken import", vec![k(), broken, bead()]),
    ]);
}
