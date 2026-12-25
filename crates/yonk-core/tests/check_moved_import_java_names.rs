//! A Java class one side moved to another package, and a use of it the other
//! side adds without an import: `p.K`, or `K` in package `p` (bead
//! yonk-1lp83.152). `check_moved_import_java.rs` has the imports.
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

const K: &str = "public class K {\n}\n";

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

/// What the message says the other side added.
const FULL: &str = "a use of `p.K`";
const BARE: &str = "a use of `K` in package `p`";

/// Exactly one finding in both side orders, in `path`, about `added`.
fn assert_found(name: &str, files: &[File], path: &str, added: &str) {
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
            message: format!("{mover} moved `p.K` to `q.K`, but {user} added {added}"),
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

/// `K` moves, and the other side adds the file `path` with `text`.
fn adds(path: &'static str, text: &str) -> Vec<File> {
    let mut files = moves(K);
    files.push(file(path, "", "", text));
    files
}

/// `K` moves, and the other side adds `text` to package `p`, as `p/U.java`.
fn bare(text: &str) -> Vec<File> {
    adds("p/U.java", &in_package("p", text))
}

/// `K` moves, and the other side adds `text` to package `u`, as `u/U.java`.
fn full(text: &str) -> Vec<File> {
    adds("u/U.java", &in_package("u", text))
}

/// A class `U` with these members.
fn class(members: &str) -> String {
    format!("public class U {{\n    {members}\n}}\n")
}

/// A class `U` whose method `m` has these statements.
fn method(statements: &str) -> String {
    class(&format!("void m() {{\n        {statements}\n    }}"))
}

#[test]
fn the_beads_cases_are_reported_once() {
    let empty = "public class U {\n}\n";
    let edits = |path, package: &str, text: &str| {
        let base = in_package(package, empty);
        let mut files = moves(K);
        files.push(file(path, &base, &base, &in_package(package, text)));
        files
    };
    let qualified = edits("u/U.java", "u", &class("p.K k = new p.K();"));
    assert_found("java-moved-qualified", &qualified, "u/U.java", FULL);
    let same_package = edits("p/U.java", "p", &class("K k = new K();"));
    assert_found("java-moved-samepkg", &same_package, "p/U.java", BARE);
}

#[test]
fn every_use_of_a_bare_name_is_reported() {
    for text in [
        "public class U extends K {\n}\n",
        "@K\npublic class U {\n}\n",
        "public record U(K k) {\n}\n",
        "public class U<T extends K> {\n}\n",
        &class("java.util.List<K> all;"),
        &class("K[] all;"),
        &class("@K int a;"),
        &class("Object o = K.class;"),
        &class("K<String> k;"),
        &method("K.run();"),
        &method("int a = K.A;"),
        &method("Runnable r = K::run;"),
        &method("java.util.function.Supplier<Object> s = K::new;"),
        &method("Object o = null; K k = (K) o;"),
        &method("Object o = null; boolean b = o instanceof K;"),
        // A variable `K` hides no type.
        &method("int K = 1; Object o = new K();"),
        // The header of a type sees no member of its supertype.
        "public class U extends Base<K> {\n}\n",
        // This supertype is another type's.
        "public class U {\n    K k;\n\n    class V extends Base {\n    }\n}\n",
        "class V extends Base {\n}\n\nclass W {\n    K k;\n}\n",
        // An import of something else.
        "import java.util.List;\n\npublic class U {\n    K k;\n}\n",
    ] {
        assert_found(text, &bare(text), "p/U.java", BARE);
    }
}

#[test]
fn every_use_of_a_full_name_is_reported() {
    for text in [
        "public class U extends p.K {\n}\n",
        "@p.K\npublic class U {\n}\n",
        &class("java.util.List<p.K> all;"),
        &class("Object o = p.K.class;"),
        &class("p.K<String> k;"),
        &class("p . K k; p.K l;"),
        &method("p.K.run();"),
        &method("int a = p.K.A;"),
        &method("Object o = p.K::new;"),
        // A type's name can't be an inherited variable.
        "public class U extends Base {\n    p.K k;\n}\n",
        // A member `p` of something else.
        &method("this.p.q(); p.K.run();"),
        // A wildcard import can't hide a full name.
        "import java.util.*;\n\npublic class U {\n    p.K k;\n}\n",
    ] {
        assert_found(text, &full(text), "u/U.java", FULL);
    }
    // In the class's own package too, once for both forms.
    let both = bare(&class("p.K k = new K();"));
    assert_found("both forms", &both, "p/U.java", FULL);
}

#[test]
fn a_dotted_package_is_reported() {
    let (old, new) = (in_package("a.b", K), in_package("a.c", K));
    for (path, text, added) in [
        (
            "u/U.java",
            in_package("u", &class("a.b.K k = new a.b.K();")),
            "a use of `a.b.K`",
        ),
        (
            "u/U.java",
            in_package("u", &method("a.b.K.run();")),
            "a use of `a.b.K`",
        ),
        (
            "a/b/U.java",
            in_package("a.b", &class("K k;")),
            "a use of `K` in package `a.b`",
        ),
    ] {
        let files = [
            file("a/b/K.java", &old, "", &old),
            file("a/c/K.java", "", &new, ""),
            file(path, "", "", &text),
        ];
        assert_parses(added, &files);
        for side in SIDES {
            let found = findings(added, &files, side);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert!(found[0].message.ends_with(added), "{found:?}");
        }
    }
}

#[test]
fn another_place_of_the_use_or_the_class_is_reported() {
    // A second use, where the moving side repaired the first.
    let text = |uses: &str| in_package("u", &class(&format!("int a;\n    int b;\n    {uses}")));
    let base = "p.K one;\n    int c;\n    int d;\n    int e;\n    int f;";
    let mut files = moves(K);
    files.push(file(
        "u/U.java",
        &text(base),
        &text(&base.replace("p.K", "q.K")),
        &text(&format!("{base}\n    p.K two;")),
    ));
    assert_found("a second use", &files, "u/U.java", FULL);

    // `K` leaves the file it shared with its new user.
    let a = "public class A {\n}\n";
    let used = "public class A {\n    K k;\n}\n";
    let with_k = |a: &str| in_package("p", &format!("{a}\nclass K {{\n    int a;\n}}\n"));
    let files = [
        File {
            merged: Some(in_package("p", used)),
            ..file("p/A.java", &with_k(a), &in_package("p", a), &with_k(used))
        },
        file("q/K.java", "", &in_package("q", K), ""),
    ];
    assert_found("out of a shared file", &files, "p/A.java", BARE);

    let (old, new) = (in_package("p", K), in_package("q", K));
    for (path, package, member, added) in [
        ("m/src/test/java/p/U.java", "p", "K k;", BARE),
        ("m/src/test/java/u/U.java", "u", "p.K k;", FULL),
        ("m/src/main/java/p/U.java", "p", "K k;", BARE),
    ] {
        let files = [
            file("m/src/main/java/p/K.java", &old, "", &old),
            file("m/src/main/java/q/K.java", "", &new, ""),
            file(path, "", "", &in_package(package, &class(member))),
        ];
        assert_found(path, &files, path, added);
    }
}

#[test]
fn a_bare_name_that_may_mean_something_else_is_silent() {
    for text in [
        // A nested or local type.
        &class("K k;\n\n    static class K {\n    }"),
        &class("K k;\n\n    interface K {\n    }"),
        &method("class K {\n        }\n        new K();"),
        // A type parameter.
        "public class U<K> {\n    K k;\n}\n",
        &class("<K> K get() {\n        return null;\n    }"),
        // A supertype's member.
        "public class U extends Base {\n    K k;\n}\n",
        "public class U implements I {\n    K k;\n}\n",
        "public interface U extends I {\n    K k();\n}\n",
        "public enum U implements I {\n    A;\n\n    K k;\n}\n",
        "public record U(K k) implements I {\n}\n",
        "public class U extends Base {\n    class V {\n        K k;\n    }\n}\n",
        "public class U extends Base {\n    void m() {\n        K.run();\n    }\n}\n",
        &method("new Base() {\n            K k;\n        };"),
        // An import.
        "import z.K;\n\npublic class U {\n    K k;\n}\n",
        "import z.Z.K;\n\npublic class U {\n    K k;\n}\n",
        "import static z.Z.K;\n\npublic class U {\n    K k;\n}\n",
        // A wildcard import.
        "import z.*;\n\npublic class U {\n    K k;\n}\n",
        "import static z.Z.*;\n\npublic class U {\n    K k;\n}\n",
        // A variable.
        &class("Base K;\n\n    void m() {\n        K.run();\n    }"),
        &class("void m(Base K) {\n        K.run();\n    }"),
        &method("int K = 2; Object o = K::hashCode; int b = (K) + 1;"),
        &method("java.util.function.Consumer<Base> c = K -> K.run();"),
        // Members of something else.
        &method("Base outer = null; Object o = outer.new K();"),
        &method("Base b = null; b.K.run(); b.K();"),
        &class("z.K k;"),
        &class("void K() {\n    }"),
        // A nested type through the class is not reported yet.
        &class("K.Inner k;"),
        // No code.
        &class("// K\n    String s = \"K\";"),
    ] {
        assert_silent(text, &bare(text));
    }
    let other = full(&class("K k;"));
    assert_silent("another package", &other);
}

#[test]
fn a_bare_name_of_java_lang_is_silent() {
    for name in ["Record", "Module", "Process", "EnumDesc"] {
        let class = format!("public class {name} {{\n}}\n");
        let mut files = moves(&class);
        let user = in_package("p", &format!("public class U {{\n    {name} k;\n}}\n"));
        files.push(file("p/U.java", "", "", &user));
        assert_silent(name, &files);
        // The full name is clear.
        let user = in_package("u", &format!("public class U {{\n    p.{name} k;\n}}\n"));
        files[2] = file("u/U.java", "", "", &user);
        for side in SIDES {
            assert_eq!(findings(name, &files, side).len(), 1, "{name}");
        }
    }
}

#[test]
fn a_package_that_may_be_a_variable_or_a_class_is_silent() {
    for text in [
        // A variable.
        &method("Base p = null; p.K.run();"),
        &class("void m(Base p) {\n        p.K.run();\n    }"),
        &class("Base p;\n\n    void m() {\n        p.K.run();\n    }"),
        &method("for (Base p : all()) { p.K.run(); }"),
        &method("java.util.function.Consumer<Base> c = p -> p.K.run();"),
        // It may be inherited or imported.
        "public class U extends Base {\n    void m() {\n        p.K.run();\n    }\n}\n",
        &method("new Base() {\n            int a = p.K.A;\n        };"),
        "import static z.Z.*;\n\npublic class U {\n    int a = p.K.A;\n}\n",
        "import static z.Z.p;\n\npublic class U {\n    int a = p.K.A;\n}\n",
        // A class.
        "import x.p;\n\npublic class U {\n    p.K k;\n}\n",
        &class("p.K k;\n\n    static class p {\n    }"),
        "public class U<p> {\n    p.K k;\n}\n",
        "public class U {\n    p.K k;\n}\n\nclass p {\n}\n",
        // Another name that ends the same, or a field.
        &class("x.p.K k;"),
        &method("this.p.K.run();"),
        &method("Object o = p.K;"),
        // A nested type through the class is not reported yet.
        &class("p.K.Inner k;"),
        &class("// p.K\n    String s = \"p.K\";"),
    ] {
        assert_silent(text, &full(text));
    }

    // A package named like a class.
    let files = [
        file("P/K.java", &in_package("P", K), "", &in_package("P", K)),
        file("q/K.java", "", &in_package("q", K), ""),
        file("u/U.java", "", "", &in_package("u", &class("P.K k;"))),
    ];
    assert_silent("uppercase", &files);

    // A class `p` in another file of the merge.
    let mut files = full(&class("p.K k;"));
    let p = in_package("u", "class p {\n    static class K {\n    }\n}\n");
    files.push(same("u/P.java", &p));
    assert_silent("in the merge", &files);
    files[3] = same("u/P.kt", "package u\n\nclass p\n");
    assert_silent("in Kotlin", &files);
}

#[test]
fn an_unchanged_file_may_hide_the_break() {
    let full = full(&class("p.K k;"));
    let bare = bare(&class("K k;"));
    let old = in_package("p", K);
    let cases = [
        ("no other file", None, false, false),
        ("the class", Some(("b/p/K.java", Some(old))), true, true),
        ("unreadable", Some(("b/p/K.java", None)), true, true),
        (
            "elsewhere",
            Some(("s/K.java", Some(in_package("s", K)))),
            false,
            false,
        ),
        // It hides the package, but no bare name.
        ("a class p", Some(("u/p.java", None)), true, false),
        ("a Kotlin class p", Some(("u/p.kt", None)), true, false),
    ];
    for side in SIDES {
        for (name, other, full_silent, bare_silent) in &cases {
            for (files, silent) in [(&full, full_silent), (&bare, bare_silent)] {
                let repo = Repo {
                    files: other.iter().cloned().collect(),
                    ..Repo::default()
                };
                let found = findings_in(name, files, side, Some(&repo));
                assert_eq!(found.len(), usize::from(!silent), "{name} ({side:?})");
                assert_eq!(repo.listings.get(), 1, "{name} ({side:?})");
            }
        }
        for files in [&full, &bare] {
            let unlisted = Repo {
                unlisted: true,
                ..Repo::default()
            };
            assert_eq!(findings_in("unlisted", files, side, Some(&unlisted)), []);
            assert_eq!(findings_in("none", files, side, None), []);
        }
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    for (path, package, name, other) in [
        ("p/U.java", "p", "K", "p/V.java"),
        ("u/U.java", "u", "p.K", "u/V.java"),
    ] {
        let used = in_package(package, &class(&format!("{name} k;")));
        let with = |user: File| {
            let mut files = moves(K);
            files.push(user);
            files
        };
        let both = with(file(path, "", &used, &used));
        let mut also = with(file(path, "", "", &used));
        also.push(file(other, "", &used.replace('U', "V"), ""));
        let mut in_base = also.clone();
        in_base[3] = same(other, &used.replace('U', "V"));
        let edited = used.replace(" k;", " k;\n    int a;");
        let resolved = File {
            merged: Some(in_package(package, &class("q.K k;"))),
            ..file(path, "", "", &used)
        };
        for (what, files) in [
            ("the moving side alone", with(file(path, "", &used, ""))),
            ("both sides", both),
            ("the moving side has one elsewhere", also),
            ("base has one elsewhere", in_base),
            ("in base", with(same(path, &used))),
            ("in base, file edited", with(file(path, &used, &used, &edited))),
            ("only the move", moves(K)),
            (
                "only the use",
                vec![same("p/K.java", &old), file(path, "", "", &used)],
            ),
            (
                "both moved it",
                vec![
                    file("p/K.java", &old, "", ""),
                    file("q/K.java", "", &new, &new),
                    file(path, "", "", &used),
                ],
            ),
            ("resolved", with(resolved)),
            ("the class is still there", {
                let mut files = with(file(path, "", "", &used));
                files.push(same("other/K.java", &old));
                files
            }),
        ] {
            assert_silent(&format!("{name}: {what}"), &files);
        }
        // A tree that may see another class.
        let elsewhere = [
            file("a/src/main/java/p/K.java", &old, "", &old),
            file("a/src/main/java/q/K.java", "", &new, ""),
            file("b/src/main/java/x/U.java", "", "", &used),
        ];
        assert_silent(&format!("{name}: another module"), &elsewhere);
    }

    // The new user moved along with the class.
    let text = |package: &str, members: &str| {
        in_package(package, &class(&format!("int a;\n    int b;\n    int c;{members}")))
    };
    let mut files = moves(K);
    files.push(file(
        "p/U.java",
        &text("p", ""),
        &text("q", ""),
        &text("p", "\n    K k;"),
    ));
    assert_silent("the file moved too", &files);
}

/// The other uses are unknown, so the class may still be there.
#[test]
fn a_file_that_cannot_be_read_is_silent() {
    for files in [bare(&class("K k;")), full(&class("p.K k;"))] {
        for broken in [
            same("p/X.java", "package p;\n\nclass X { K {{{ (\n"),
            same("p/K.kt", "package p\n\nclass K\n"),
        ] {
            let mut files = files.clone();
            files.push(broken);
            for side in SIDES {
                assert_eq!(findings("unreadable", &files, side), [], "{side:?}");
            }
        }
    }
}
