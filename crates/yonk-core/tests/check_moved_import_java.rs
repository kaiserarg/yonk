//! A Java class one side moved to another package, and an import of it from
//! the old package the other side adds (bead yonk-g4j6f).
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

/// `r/B.java` with these import lines.
fn user(imports: &str) -> String {
    format!("package r;\n\n{imports}\n\npublic class B {{\n}}\n")
}

/// `class` moves, and the other side adds `r/B.java` with `imports`.
fn case(class: &str, imports: &str) -> Vec<File> {
    let mut files = moves(class);
    files.push(file("r/B.java", "", "", &user(imports)));
    files
}

/// The bead's case and more files.
fn bead_and(extra: impl IntoIterator<Item = File>) -> Vec<File> {
    let mut files = case(K, "import p.K;");
    files.extend(extra);
    files
}

/// The bead's case with `r/B.java` replaced.
fn bead_with(user: File) -> Vec<File> {
    let mut files = moves(K);
    files.push(user);
    files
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
    /// `read` leaves out the last text.
    short: bool,
    listings: Cell<usize>,
    reads: Cell<usize>,
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.listings.set(self.listings.get() + 1);
        let named = |path: &str| names.iter().any(|n| path.rsplit('/').next() == Some(n));
        let paths = self.files.iter().map(|(path, _)| path.to_string());
        (!self.unlisted).then(|| paths.filter(|p| named(p)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p)?.1.clone();
        let mut texts: Vec<_> = paths.iter().map(text).collect();
        if self.short {
            texts.pop();
        }
        texts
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

/// Exactly one finding in both side orders, in `path`, about `import`.
fn assert_found(name: &str, files: &[File], path: &str, import: &str) {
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
            message: format!("{mover} moved `p.K` to `q.K`, but {user} added `{import}`"),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for side in SIDES {
        assert_eq!(findings(name, files, side), [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = bead_with(file(
        "r/B.java",
        "",
        "",
        "package r;\n\nimport p.K;\n\npublic class B {\n    K k;\n}\n",
    ));
    assert_found("bead", &files, "r/B.java", "import p.K");
    assert_eq!(
        findings("bead", &files, MergeSide::Theirs)[0].message,
        "theirs moved `p.K` to `q.K`, but ours added `import p.K`"
    );
}

#[test]
fn a_static_import_of_a_member_that_moved_is_reported() {
    let class = "public class K {\n    public static final int A = 1, M = 2;\n\n    \
                 public static void run() {\n    }\n}\n";
    let enumeration = "public enum K {\n    ONE,\n    TWO;\n\n    static int size() {\n        \
                       return 2;\n    }\n}\n";
    let interface = "public interface K {\n    int M = 1;\n}\n";
    for (name, class, import) in [
        ("field", class, "import static p.K.A"),
        ("second declarator", class, "import static p.K.M"),
        ("method", class, "import static p.K.run"),
        ("star", class, "import static p.K.*"),
        ("enum constant", enumeration, "import static p.K.TWO"),
        ("enum method", enumeration, "import static p.K.size"),
        ("interface field", interface, "import static p.K.M"),
    ] {
        let files = case(class, &format!("{import};"));
        assert_found(name, &files, "r/B.java", import);
    }
}

#[test]
fn two_imports_in_a_file_are_one_finding() {
    let class = "public class K {\n    public static int a;\n}\n";
    let files = case(class, "import p.K;\nimport static p.K.a;");
    assert_found("both forms", &files, "r/B.java", "import p.K");
}

#[test]
fn every_kind_of_type_is_reported() {
    for class in [
        "public interface K {\n}\n",
        "public enum K {\n    A\n}\n",
        "public record K(int a) {\n}\n",
        "public @interface K {\n}\n",
    ] {
        assert_found(class, &case(class, "import p.K;"), "r/B.java", "import p.K");
    }
}

#[test]
fn other_ways_to_move_or_import_are_reported() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    let b = file("r/B.java", "", "", &user("import p.K;"));
    let in_place = [file("p/K.java", &old, &new, &old), b.clone()];
    assert_found("package line", &in_place, "r/B.java", "import p.K");

    let license = |text: &str| format!("/*\n * License; package x;\n */\n{text}");
    let licensed = [
        file("p/K.java", &license(&old), "", &license(&old)),
        file("q/K.java", "", &license(&new), ""),
        b,
    ];
    assert_found("license", &licensed, "r/B.java", "import p.K");

    let base = user("import java.util.List;");
    let existing = file(
        "r/B.java",
        &base,
        &base,
        &user("import java.util.List;\nimport p.K;"),
    );
    let files = bead_with(existing);
    assert_found("existing file", &files, "r/B.java", "import p.K");
}

#[test]
fn maven_source_trees_are_reported() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    for path in [
        "m/src/main/java/r/B.java",
        "m/src/test/java/r/B.java",
        "m/src/integrationTest/java/r/B.java",
    ] {
        let files = [
            file("m/src/main/java/p/K.java", &old, "", &old),
            file("m/src/main/java/q/K.java", "", &new, ""),
            file(path, "", "", &user("import p.K;")),
        ];
        assert_found(path, &files, path, "import p.K");
    }
}

#[test]
fn an_import_of_the_whole_package_is_silent() {
    let mut files = case(K, "import p.*;");
    files.push(same("p/L.java", "package p;\n\npublic class L {\n}\n"));
    assert_parses("p.*", &files);
    assert_silent("p.*", &files);
}

#[test]
fn a_class_in_the_package_elsewhere_in_the_given_files_is_silent() {
    let (path, text) = ("other/src/p/K.java", in_package("p", K));
    for (name, twin) in [
        ("given, but unchanged", same(path, &text)),
        ("added with the import", file(path, "", "", &text)),
    ] {
        let files = bead_and([twin]);
        assert_parses(name, &files);
        assert_silent(name, &files);
    }
}

/// As the CLI runs it: the merge's files don't include the unchanged one.
#[test]
fn an_unchanged_class_in_the_old_package_is_silent() {
    let old = in_package("p", K);
    let files = [
        file("a/src/main/java/p/K.java", &old, "", &old),
        file("a/src/main/java/q/K.java", "", &in_package("q", K), ""),
        file("a/src/main/java/r/B.java", "", "", &user("import p.K;")),
    ];
    let twin = "b/src/main/java/p/K.java";
    let kotlin = "b/src/main/kotlin/p/K.kt";
    let broken = format!("{old}class {{{{ (");
    let unclear = in_package("p/* c */", K);
    let other_class = in_package("p", "class L {\n}\n");
    let cases = [
        ("the class", twin, Some(old.clone()), true),
        ("another directory", "gen/K.java", Some(old.clone()), true),
        ("can't be read", twin, None, true),
        ("a syntax error", twin, Some(broken), true),
        ("package unclear", twin, Some(unclear), true),
        ("Kotlin", kotlin, Some("package p\n\nclass K\n".into()), true),
        ("another package", "b/s/K.java", Some(in_package("s", K)), false),
        ("another class", "b/p/K.java", Some(other_class), false),
        ("another file name", "b/p/XK.java", Some(old.clone()), false),
        // Ours' tree still has the file that theirs moved.
        ("the moved file", "a/src/main/java/p/K.java", Some(old.clone()), false),
    ];
    for side in SIDES {
        for (name, path, text, silent) in &cases {
            let repo = Repo {
                files: vec![(path, text.clone())],
                ..Repo::default()
            };
            let found = findings_in(name, &files, side, Some(&repo));
            assert_eq!(found.len(), usize::from(!silent), "{name} ({side:?})");
        }
    }
}

#[test]
fn a_repository_that_cannot_answer_is_silent() {
    let files = bead_and([]);
    let elsewhere = || vec![("b/s/K.java", Some(in_package("s", K)))];
    for side in SIDES {
        let full = Repo {
            files: elsewhere(),
            ..Repo::default()
        };
        assert_eq!(findings_in("full", &files, side, Some(&full)).len(), 1);
        let unlisted = Repo {
            unlisted: true,
            ..Repo::default()
        };
        assert_eq!(findings_in("unlisted", &files, side, Some(&unlisted)), []);
        let short = Repo {
            files: elsewhere(),
            short: true,
            ..Repo::default()
        };
        assert_eq!(findings_in("short", &files, side, Some(&short)), []);
        assert_eq!(findings_in("none", &files, side, None), []);
    }
}

#[test]
fn the_repository_is_not_read_without_an_import_to_report() {
    let cases = [
        ("only the move", moves(K), 0),
        ("import p.*", case(K, "import p.*;"), 0),
        ("only the import", case(K, "import p.K;").split_off(2), 0),
        ("the bead's case", bead_and([]), 1),
    ];
    for (name, files, listings) in cases {
        for side in SIDES {
            let repo = Repo::default();
            let found = findings_in(name, &files, side, Some(&repo));
            assert_eq!(found.len(), listings, "{name} ({side:?})");
            assert_eq!(repo.listings.get(), listings, "{name} ({side:?})");
            assert_eq!(repo.reads.get(), 0, "{name} ({side:?})");
        }
    }
}

/// `check_moved_import_java_nested.rs` has `import p.K.Inner`.
#[test]
fn nested_classes_are_silent() {
    let class = "public class K {\n    public static class Inner {\n    }\n}\n";
    for import in [
        "import p.K.*;",
        "import static p.K.Inner;",
        "import static p.K.Inner.*;",
    ] {
        let files = case(class, import);
        assert_parses(import, &files);
        assert_silent(import, &files);
    }

    // `p.O.K` moves to `q.O2.K`.
    let outer = |package: &str, name: &str, body: &str| {
        in_package(package, &format!("public class {name} {{\n{body}}}\n"))
    };
    let nested = "    public static class K {\n    }\n";
    let old = outer("p", "O", nested);
    let files = [
        file("p/O.java", &old, &outer("p", "O", ""), &old),
        file(
            "q/O2.java",
            &outer("q", "O2", ""),
            &outer("q", "O2", nested),
            &outer("q", "O2", ""),
        ),
        file("r/B.java", "", "", &user("import p.O.K;")),
    ];
    assert_parses("nested class", &files);
    assert_silent("nested class", &files);
}

#[test]
fn a_static_import_of_an_unclear_member_is_silent() {
    let class = "public class K extends Base {\n    int own;\n    private static int hidden;\n}\n";
    for member in ["inherited", "own", "hidden"] {
        let files = case(class, &format!("import static p.K.{member};"));
        assert_parses(member, &files);
        assert_silent(member, &files);
    }

    // The member did not move along: only the check for deleted names reports it.
    let old = in_package("p", "public class K {\n    public static int a;\n}\n");
    let files = [
        file("p/K.java", &old, "", &old),
        file("q/K.java", "", &in_package("q", K), ""),
        file("r/B.java", "", "", &user("import static p.K.a;")),
    ];
    assert_parses("left behind", &files);
    for side in SIDES {
        let found = findings("left behind", &files, side);
        let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["a"], "{side:?}");
    }
}

#[test]
fn uncertain_cases_are_silent() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    let import = user("import p.K;");
    let elsewhere = [
        file("a/src/main/java/p/K.java", &old, "", &old),
        file("a/src/main/java/q/K.java", "", &new, ""),
        file("b/src/main/java/r/B.java", "", "", &import),
    ];
    let cases = [
        (
            "Kotlin declares it",
            bead_and([same("p/K.kt", "package p\n\nclass K\n")]),
        ),
        (
            "two new homes",
            bead_and([file("s/K.java", "", &in_package("s", K), "")]),
        ),
        (
            "a broken file mentions it",
            bead_and([same("p/X.java", "package p;\n\nclass K {{{ (\n")]),
        ),
        (
            "an unreadable package",
            bead_and([same("s/K.java", "package s./* c */t;\n\nclass K {\n}\n")]),
        ),
        ("another module", elsewhere.to_vec()),
        (
            "an unreadable import",
            case(K, "import p./* c */K;"),
        ),
    ];
    for (name, files) in cases {
        assert_silent(name, &files);
    }
}

#[test]
fn breaks_that_are_not_the_merges_are_silent() {
    let (old, new) = (in_package("p", K), in_package("q", K));
    let import = user("import p.K;");
    let mut resolved = file("r/B.java", "", "", &import);
    resolved.merged = Some(user("import q.K;"));
    let one_side = [
        file("p/K.java", &old, "", &old),
        file("q/K.java", "", &new, ""),
        file("r/B.java", "", &import, ""),
    ];
    let cases = [
        (
            "the mover imports it too",
            bead_and([file("r/C.java", "", &import.replace("B", "C"), "")]),
        ),
        ("in base", bead_with(same("r/B.java", &import))),
        (
            "in base, file edited",
            bead_with(file(
                "r/B.java",
                &import,
                &import,
                &import.replace("import p.K;", "import java.util.List;\nimport p.K;"),
            )),
        ),
        (
            "both moved it",
            vec![
                file("p/K.java", &old, "", ""),
                file("q/K.java", "", &new, &new),
                file("r/B.java", "", "", &import),
            ],
        ),
        ("one side did both", one_side.to_vec()),
        ("only the move", moves(K)),
        (
            "only the import",
            vec![
                same("p/K.java", &old),
                file("r/B.java", "", "", &import),
            ],
        ),
        ("resolved", bead_with(resolved)),
    ];
    for (name, files) in cases {
        assert_parses(name, &files);
        assert_silent(name, &files);
    }
}
