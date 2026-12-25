//! A Java class one side moved to another package, and a type nested in it the
//! other side adds a use of by its old name: `import p.K.In`, or `p.K.In` as a
//! type (bead yonk-1lp83.245). `check_moved_import_java_names.rs` has `p.K`.
use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that moves the class,
/// on the side that adds the import and in the merge (`None`: Git's).
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    moved: String,
    used: String,
    merged: Option<String>,
}

fn file(path: &'static str, base: &str, moved: &str, used: &str) -> File {
    File {
        path,
        base: base.to_string(),
        moved: moved.to_string(),
        used: used.to_string(),
        merged: None,
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const K: &str = "public class K {\n    public static class In {\n    }\n}\n";

fn in_package(package: &str, text: &str) -> String {
    format!("package {package};\n\n{text}")
}

/// `class` moves from `p/K.java` to `q/K.java`.
fn moves(class: &str) -> Vec<File> {
    let (old, new) = (in_package("p", class), in_package("q", class));
    vec![
        file("p/K.java", &old, "", &old),
        file("q/K.java", "", &new, ""),
    ]
}

/// The merged texts, by Git unless given: clean, and the same in both orders.
fn merged(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = |f: &File| {
        f.merged.clone().unwrap_or_else(|| {
            let text = merge(f, &f.moved, &f.used);
            assert_eq!(text, merge(f, &f.used, &f.moved), "{name}");
            text
        })
    };
    files.iter().map(text).collect()
}

/// The files of a repository, a text `None` if it can't be read.
#[derive(Default)]
struct Repo {
    files: Vec<(&'static str, Option<String>)>,
    /// Its files can't be listed.
    unlisted: bool,
    listings: Cell<usize>,
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.listings.set(self.listings.get() + 1);
        let named = |path: &str| names.iter().any(|n| path.rsplit('/').next() == Some(n));
        let paths = self.files.iter().map(|(path, _)| path.to_string());
        (!self.unlisted).then(|| paths.filter(|p| named(p)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p)?.1.clone();
        paths.iter().map(text).collect()
    }
}

/// The broken references when `side` moves the class, in a repository without
/// other files of its name.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    findings_in(name, files, side, Some(&Repo::default()))
}

/// [`findings`], with the files the merge did not change in `repo`.
fn findings_in(
    name: &str,
    files: &[File],
    side: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let merged = merged(name, files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.moved, &f.used),
                MergeSide::Theirs => (&f.used, &f.moved),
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
    let mut found = match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    };
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Every Java text of the case parses, so a silent check has another reason.
fn assert_parses(name: &str, files: &[File]) {
    for f in files.iter().filter(|f| f.path.ends_with(".java")) {
        let lang = Language::from_path(Path::new(f.path)).unwrap();
        for src in [&f.base, &f.moved, &f.used] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
}

const TYPE: &str = "a use of `p.K.In`";
const IMPORT: &str = "`import p.K.In`";

/// Exactly one finding in both side orders, in `path`, about `added`.
fn assert_found(name: &str, files: &[File], path: &str, added: &str) {
    assert_moved(name, files, path, ["p", "q"], added);
}

/// [`assert_found`], for a move of `K` between these packages.
fn assert_moved(name: &str, files: &[File], path: &str, [from, to]: [&str; 2], added: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let (mover, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "K".to_string(),
            side: Some(side),
            message: format!("{mover} moved `{from}.K` to `{to}.K`, but {user} added {added}"),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        assert_eq!(findings(name, files, side), [], "{name} ({side:?})");
    }
}

/// `class` moves, and the other side adds `text` to package `r`, as `r/U.java`.
fn adds_for(class: &str, text: &str) -> Vec<File> {
    let mut files = moves(class);
    files.push(file("r/U.java", "", "", &in_package("r", text)));
    files
}

/// [`adds_for`] the class [`K`].
fn adds(text: &str) -> Vec<File> {
    adds_for(K, text)
}

/// A class `U` with these members.
fn class(members: &str) -> String {
    format!("public class U {{\n    {members}\n}}\n")
}

/// A class `U` whose method `m` has these statements.
fn method(statements: &str) -> String {
    class(&format!("void m() {{\n        {statements}\n    }}"))
}

/// A class `U` that imports `path`.
fn imports(path: &str) -> String {
    format!("import {path};\n\npublic class U {{\n}}\n")
}

/// The two forms: what the other side adds, and what the message says of it.
fn forms() -> [(String, &'static str); 2] {
    [(class("p.K.In k;"), TYPE), (imports("p.K.In"), IMPORT)]
}

#[test]
fn the_beads_case_is_reported_once() {
    let base = in_package("r", "public class U {\n}\n");
    let user = "public class U {\n  Object f() {\n    return new p.K.In();\n  }\n}\n";
    let mut files = moves(K);
    files.push(file("r/U.java", &base, &base, &in_package("r", user)));
    assert_found("java-moved-nested", &files, "r/U.java", TYPE);
}

#[test]
fn every_use_as_a_type_is_reported() {
    for text in [
        &class("p.K.In k;"),
        &class("void m(p.K.In k) {\n    }"),
        &class("p.K.In m() {\n        return null;\n    }"),
        &class("java.util.List<p.K.In> all;"),
        &class("p.K.In[] all;"),
        &class("p.K.In<String> k;"),
        &class("p.K<String>.In k;"),
        &class("@p.K.In int a;"),
        &class("p . K . In k; p.K.In l;"),
        "public class U extends p.K.In {\n}\n",
        "public class U implements p.K.In {\n}\n",
        "@p.K.In\npublic class U {\n}\n",
        "@p.K.In(1)\npublic class U {\n}\n",
        "public class U<T extends p.K.In> {\n}\n",
        &method("Object o = new p.K.In[1];"),
        &method("Object o = null; boolean b = o instanceof p.K.In;"),
        &method("Object o = null; Object k = (p.K.In) o;"),
        // A type's name can't be an inherited variable.
        "public class U extends Base {\n    p.K.In k;\n}\n",
        // A wildcard import can't hide a full name.
        "import java.util.*;\n\npublic class U {\n    p.K.In k;\n}\n",
    ] {
        assert_found(text, &adds(text), "r/U.java", TYPE);
    }
}

#[test]
fn an_import_is_reported_once_with_its_uses() {
    assert_found("import", &adds(&imports("p.K.In")), "r/U.java", IMPORT);
    let both = "import p.K.In;\n\npublic class U {\n    In a;\n    p.K.In b;\n}\n";
    assert_found("both", &adds(both), "r/U.java", IMPORT);
    let full = class("p.K a;\n    p.K.In b;");
    assert_found("the class too", &adds(&full), "r/U.java", "a use of `p.K`");
}

#[test]
fn every_kind_of_class_and_nested_type_is_reported() {
    for moved in [
        "public class K {\n    public interface In {\n    }\n}\n",
        "public class K {\n    public enum In {\n        A\n    }\n}\n",
        "public class K {\n    public record In(int a) {\n    }\n}\n",
        "public class K {\n    public @interface In {\n    }\n}\n",
        "public class K {\n    public class In {\n    }\n}\n",
        // An interface's members are public.
        "public interface K {\n    class In {\n    }\n}\n",
        "public interface K {\n    record In(int a) {\n    }\n}\n",
        "public @interface K {\n    enum In {\n        A\n    }\n}\n",
        "public enum K {\n    A;\n\n    public static class In {\n    }\n}\n",
        "public record K(int a) {\n    public static class In {\n    }\n}\n",
    ] {
        for (text, added) in forms() {
            assert_found(moved, &adds_for(moved, &text), "r/U.java", added);
        }
    }
}

#[test]
fn other_packages_and_places_are_reported() {
    for (text, added) in [
        (class("a.b.K.In k;"), "a use of `a.b.K.In`"),
        (imports("a.b.K.In"), "`import a.b.K.In`"),
    ] {
        let files = [
            file("a/b/K.java", &in_package("a.b", K), "", &in_package("a.b", K)),
            file("a/c/K.java", "", &in_package("a.c", K), ""),
            file("r/U.java", "", "", &in_package("r", &text)),
        ];
        assert_moved("dotted", &files, "r/U.java", ["a.b", "a.c"], added);
    }

    // In the class's own package, where `In` need not be public.
    let hidden = K.replace("    public ", "    ");
    for class in [K, &hidden] {
        for (text, added) in forms() {
            let mut files = moves(class);
            files.push(file("p/U.java", "", "", &in_package("p", &text)));
            assert_found(class, &files, "p/U.java", added);
        }
    }

    // A test of the module.
    let (old, new) = (in_package("p", K), in_package("q", K));
    for (text, added) in forms() {
        let path = "m/src/test/java/r/U.java";
        let files = [
            file("m/src/main/java/p/K.java", &old, "", &old),
            file("m/src/main/java/q/K.java", "", &new, ""),
            file(path, "", "", &in_package("r", &text)),
        ];
        assert_found("a test", &files, path, added);
    }
}

#[test]
fn a_type_not_written_in_the_class_is_silent() {
    for moved in [
        "public class K {\n}\n",
        "public class K extends Base {\n}\n",
        "public class K implements Base {\n    int In;\n\n    void In() {\n    }\n}\n",
        // Deeper, or local.
        "public class K {\n    public static class A {\n        public static class In {\n        }\n    }\n}\n",
        "public class K {\n    void m() {\n        class In {\n        }\n    }\n}\n",
        // Another package could not use it before the merge either.
        "public class K {\n    private static class In {\n    }\n}\n",
        "public class K {\n    static class In {\n    }\n}\n",
        "public class K {\n    protected static class In {\n    }\n}\n",
        "class K {\n    public static class In {\n    }\n}\n",
        "interface K {\n    class In {\n    }\n}\n",
    ] {
        for (text, _) in forms() {
            assert_silent(moved, &adds_for(moved, &text));
        }
    }
    // Private is hidden from the class's own package too.
    let private = K.replace("    public ", "    private ");
    for (text, _) in forms() {
        let mut files = moves(&private);
        files.push(file("p/U.java", "", "", &in_package("p", &text)));
        assert_silent("private", &files);
    }
}

/// The class moved without the nested type: not this check's finding.
#[test]
fn a_type_that_did_not_move_along_is_not_blamed_on_the_move() {
    for left in ["public class K {\n}\n", "public class K extends Base {\n}\n"] {
        for (text, _) in forms() {
            let mut files = adds(&text);
            files[1] = file("q/K.java", "", &in_package("q", left), "");
            assert_parses(left, &files);
            for side in SIDES {
                let found = findings(left, &files, side);
                assert!(found.iter().all(|f| f.symbol != "K"), "{found:?}");
            }
        }
    }
}

#[test]
fn a_package_that_may_be_something_else_is_silent() {
    for text in [
        // A variable.
        &method("Base p = null; p.K.In k;"),
        &class("Base p;\n    p.K.In k;"),
        &class("void m(Base p, p.K.In k) {\n    }"),
        // A type.
        "import x.p;\n\npublic class U {\n    p.K.In k;\n}\n",
        &class("p.K.In k;\n\n    static class p {\n    }"),
        "public class U<p> {\n    p.K.In k;\n}\n",
        "public class U {\n    p.K.In k;\n}\n\nclass p {\n}\n",
        // A cast may be a subtraction from an inherited or imported variable.
        "public class U extends Base {\n    int a = (p.K.In) - 1;\n}\n",
        "import static z.Z.*;\n\npublic class U {\n    Object a = (p.K.In) z();\n}\n",
        // Another name that ends the same.
        &class("x.p.K.In k;"),
        &class("// p.K.In\n    String s = \"p.K.In\";"),
    ] {
        assert_silent(text, &adds(text));
    }

    // A class `p` in another file of the merge.
    let p = "class p {\n    static class K {\n        static class In {\n        }\n    }\n}\n";
    let mut files = adds(&class("p.K.In k;"));
    files.push(same("r/P.java", &in_package("r", p)));
    assert_silent("in the merge", &files);
    files[3] = same("r/P.kt", "package r\n\nclass p\n");
    assert_silent("in Kotlin", &files);
}

#[test]
fn an_unchanged_file_may_hide_the_break() {
    let elsewhere = Some(in_package("s", K));
    // Whether the type is silent, and the import.
    let cases = [
        ("no other file", None, [false, false]),
        ("elsewhere", Some(("s/K.java", elsewhere)), [false, false]),
        (
            "the class",
            Some(("b/p/K.java", Some(in_package("p", K)))),
            [true, true],
        ),
        ("unreadable", Some(("b/p/K.java", None)), [true, true]),
        (
            "in Kotlin",
            Some(("b/p/K.kt", Some("package p\n\nclass K\n".to_string()))),
            [true, true],
        ),
        // It hides the package in the code, but not in an import.
        ("a class p", Some(("r/p.java", None)), [true, false]),
    ];
    for ((text, _), form) in forms().iter().zip(0..) {
        let files = adds(text);
        for side in SIDES {
            for (name, other, silent) in &cases {
                let repo = Repo {
                    files: other.iter().cloned().collect(),
                    ..Repo::default()
                };
                let found = findings_in(name, &files, side, Some(&repo));
                assert_eq!(found.len(), usize::from(!silent[form]), "{name} ({side:?})");
                assert_eq!(repo.listings.get(), 1, "{name} ({side:?})");
            }
            let unlisted = Repo {
                unlisted: true,
                ..Repo::default()
            };
            assert_eq!(findings_in("unlisted", &files, side, Some(&unlisted)), []);
            assert_eq!(findings_in("none", &files, side, None), []);
        }
    }
}

#[test]
fn a_class_another_file_of_the_merge_may_declare_is_silent() {
    for (text, _) in forms() {
        let mut files = adds(&text);
        files.push(same("other/K.java", &in_package("p", K)));
        assert_silent("the class is still there", &files);
        for broken in [
            same("p/X.java", "package p;\n\nclass X { K {{{ (\n"),
            same("p/K.kt", "package p\n\nclass K\n"),
        ] {
            files[3] = broken;
            for side in SIDES {
                assert_eq!(findings("unreadable", &files, side), [], "{side:?}");
            }
        }
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    for (text, _) in forms() {
        let used = in_package("r", &text);
        let other = used.replace('U', "V");
        let with = |user: File| {
            let mut files = moves(K);
            files.push(user);
            files
        };
        let also = |v: File| {
            let mut files = with(file("r/U.java", "", "", &used));
            files.push(v);
            files
        };
        let edited = used.replace("class U {", "class U {\n    int a;\n");
        let resolved = File {
            merged: Some(used.replace("p.K.In", "q.K.In")),
            ..file("r/U.java", "", "", &used)
        };
        // One side does both.
        let mut one_side = moves(K);
        one_side.push(file("r/U.java", "", &used, ""));
        for (what, files) in [
            ("the moving side alone", one_side),
            ("both sides", with(file("r/U.java", "", &used, &used))),
            ("the mover has one elsewhere", also(file("r/V.java", "", &other, ""))),
            ("base has one elsewhere", also(same("r/V.java", &other))),
            ("in base", with(same("r/U.java", &used))),
            ("in base, edited", with(file("r/U.java", &used, &used, &edited))),
            ("only the move", moves(K)),
            (
                "only the use",
                vec![same("p/K.java", &old), file("r/U.java", "", "", &used)],
            ),
            (
                "both moved it",
                vec![
                    file("p/K.java", &old, "", ""),
                    file("q/K.java", "", &new, &new),
                    file("r/U.java", "", "", &used),
                ],
            ),
            ("resolved", with(resolved)),
        ] {
            assert_silent(what, &files);
        }
        // A tree that may see another class.
        let elsewhere = [
            file("a/src/main/java/p/K.java", &old, "", &old),
            file("a/src/main/java/q/K.java", "", &new, ""),
            file("b/src/main/java/r/U.java", "", "", &used),
        ];
        assert_silent("another module", &elsewhere);
    }
}

/// What the module docs list as missed.
#[test]
fn other_forms_are_still_missed() {
    let deep = K.replace("In {\n", "In {\n        public static class Deep {\n        }\n");
    for text in [
        &class("p.K.In.Deep k;"),
        &imports("p.K.In.Deep"),
        &imports("p.K.*"),
        &imports("static p.K.In"),
        &imports("static p.K.In.*"),
    ] {
        assert_silent(text, &adds_for(&deep, text));
    }
    let mut files = moves(K);
    files.push(file("p/U.java", "", "", &in_package("p", &class("K.In k;"))));
    assert_silent("bare", &files);
}
