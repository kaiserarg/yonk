//! Java: who used a top-level type that a file no longer declares.
//!
//! The classes of a package name each other without an import, so nothing in
//! the new sources ties a user to a type that is gone, or to the file that
//! held it. [`gone`] reads the lost types off the two versions of the changed
//! file, and [`TestMap::naming_removed_java`] looks for the files of that
//! package that still name one.

use super::langpacks::{in_test_tree, sees_test_tree, squash};
use super::scan::Import;
use super::unparsed::Guess;
use super::{read_small_file, RemovedType, TestMap};
use crate::parse::{named_children, text};
use std::collections::BTreeSet;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The package and types one version of a file declares.
struct Declared {
    /// Empty for the default package.
    package: String,
    types: BTreeSet<String>,
}

fn is_type_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
    )
}

fn declared_name<'s>(node: Node, src: &'s str) -> Option<&'s str> {
    Some(text(node.child_by_field_name("name")?, src))
}

/// The top-level types of a parsed file.
fn declared(root: Node, src: &str) -> Declared {
    let mut out = Declared {
        package: String::new(),
        types: BTreeSet::new(),
    };
    for child in named_children(root) {
        if child.kind() == "package_declaration" {
            out.package = named_children(child)
                .into_iter()
                .find(|n| matches!(n.kind(), "scoped_identifier" | "identifier"))
                .map(|n| squash(text(n, src)))
                .unwrap_or_default();
        } else if is_type_declaration(child.kind()) {
            out.types
                .extend(declared_name(child, src).map(str::to_string));
        }
    }
    out
}

/// The same read off the text alone, for a version that doesn't parse: the
/// word after every `class`, `interface`, `enum` and `record`, nested types
/// and words in comments included.
fn declared_in_text(src: &str) -> Declared {
    let package = src
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("package "))
        .map(|rest| squash(rest.split(';').next().unwrap_or(rest)))
        .unwrap_or_default();
    let mut types = BTreeSet::new();
    let mut words = src
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
        .peekable();
    while let Some(word) = words.next() {
        if matches!(word, "class" | "interface" | "enum" | "record") {
            types.extend(words.peek().map(|w| w.to_string()));
        }
    }
    Declared { package, types }
}

/// The top-level types of `old` that `new` no longer declares in the same
/// package. A tree is `None` where its version doesn't parse; the package of
/// an unparsed `old` can't be told.
pub(super) fn gone(old: (&str, Option<&Tree>), new: (&str, Option<&Tree>)) -> Vec<RemovedType> {
    let read = |(src, tree): (&str, Option<&Tree>)| match tree {
        Some(tree) => declared(tree.root_node(), src),
        None => declared_in_text(src),
    };
    let before = read(old);
    // Text also shows nested types: compare like with like.
    let after = read((new.0, old.1.and(new.1)));
    let moved = before.package != after.package;
    before
        .types
        .into_iter()
        .filter(|t| moved || !after.types.contains(t))
        .map(|name| RemovedType {
            package: old.1.map(|_| before.package.clone()),
            name,
        })
        .collect()
}

/// Whether the dotted `path` is the type `name` of `package`, or goes on from
/// it. Without a package, whether any part of it is `name`.
fn leads_to(path: &str, package: Option<&str>, name: &str) -> bool {
    match package {
        None => path.split('.').any(|s| s == name),
        // The default package has no qualified names.
        Some("") => false,
        Some(package) => path
            .strip_prefix(package)
            .and_then(|r| r.strip_prefix('.'))
            .and_then(|r| r.strip_prefix(name))
            .is_some_and(|r| r.is_empty() || r.starts_with('.')),
    }
}

/// Where the file whose tree is `root` uses the top-level type `name` of
/// `package`: the top-level types that do, and `None` for its imports and
/// other top-level code. A name that stands for something else doesn't count:
/// one that is imported from elsewhere, one that a nested or local type or a
/// type parameter declares around it, and the end of a dotted name
/// (`Other.Gone`). A variable or method of that name does.
fn users(root: Node, src: &str, package: Option<&str>, name: &str) -> BTreeSet<Option<String>> {
    let mut out = BTreeSet::new();
    let mut imported = false;
    // Where a declaration in this file hides the name.
    let mut hidden: Vec<Range<usize>> = Vec::new();
    // Uses of the simple name, and of the qualified one, which nothing hides.
    let (mut simple, mut qualified) = (Vec::new(), Vec::new());
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "package_declaration" => {
                // Only its annotations can use a type.
                let children = named_children(node).into_iter();
                stack.extend(children.filter(|n| n.kind().contains("annotation")));
                continue;
            }
            "import_declaration" => {
                let mut cursor = node.walk();
                let children: Vec<Node> = node.children(&mut cursor).collect();
                let has = |kind: &str| children.iter().any(|c| c.kind() == kind);
                let path = children
                    .iter()
                    .find(|c| matches!(c.kind(), "scoped_identifier" | "identifier"))
                    .map(|n| squash(text(*n, src)))
                    .unwrap_or_default();
                if leads_to(&path, package, name) {
                    out.insert(None);
                } else if !has("static") && !has("asterisk") {
                    // `import static x.C.Gone` may bind a method or a field.
                    imported |= path.rsplit('.').next() == Some(name);
                }
                continue;
            }
            "field_access" | "scoped_type_identifier" | "scoped_identifier" => {
                if let Some(path) = super::langpacks::dotted_name(node, src, &mut stack) {
                    if path.split('.').next() == Some(name) {
                        simple.push(node.start_byte());
                    } else if leads_to(&path, package, name) {
                        qualified.push(node.start_byte());
                    }
                }
                continue;
            }
            "type_parameters" => {
                let declares = named_children(node).into_iter().any(|p| {
                    named_children(p)
                        .into_iter()
                        .any(|n| n.kind().ends_with("identifier") && text(n, src) == name)
                });
                if let (true, Some(of)) = (declares, node.parent()) {
                    hidden.push(node.start_byte()..of.end_byte());
                }
            }
            kind if is_type_declaration(kind) && declared_name(node, src) == Some(name) => {
                hidden.extend(scope(node));
            }
            _ => {}
        }
        if node.child_count() == 0 {
            if node.kind().contains("identifier") && text(node, src) == name {
                simple.push(node.start_byte());
            }
            continue;
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    if imported {
        simple.clear();
    }
    simple.retain(|at| !hidden.iter().any(|r| r.contains(at)));
    let top = named_children(root);
    for at in simple.into_iter().chain(qualified) {
        let owner = top.iter().find(|n| n.byte_range().contains(&at));
        out.insert(
            owner
                .filter(|n| is_type_declaration(n.kind()))
                .and_then(|n| declared_name(*n, src))
                .map(str::to_string),
        );
    }
    out
}

/// Where the type that `node` declares goes by its simple name: the file for
/// a top-level type, the body it is a member of, or from a local type to the
/// end of its block.
fn scope(node: Node) -> Option<Range<usize>> {
    let mut around = node.parent()?;
    if around.kind() == "enum_body_declarations" {
        around = around.parent()?;
    }
    Some(match around.kind() {
        "program" | "class_body" | "interface_body" | "enum_body" | "annotation_type_body" => {
            around.byte_range()
        }
        _ => node.start_byte()..around.end_byte(),
    })
}

/// Whether the text of an unscanned file may name `name`.
fn may_name(guess: Option<&Guess>, name: &str) -> bool {
    guess.map_or(true, |g| {
        // Its words are split at `$`.
        g.everything || name.contains('$') || g.words.contains(name)
    })
}

impl TestMap {
    /// Push the nodes that use one of the types `removed` (`(file that
    /// declared it, type)`) as a type of its package, whatever source root
    /// they are in; main code doesn't see test code. If the package is
    /// unknown, every Java file that names the type counts. So does one that
    /// couldn't be scanned, whose package is unknown too.
    pub(super) fn naming_removed_java(
        &self,
        removed: &BTreeSet<(u32, RemovedType)>,
        out: &mut Vec<u32>,
    ) {
        for (i, f) in self.files.iter().enumerate() {
            if f.lang.name() != "java" {
                continue;
            }
            let file = i as u32;
            // The file that lost the type is seeded as a whole.
            let mut names = removed.iter().filter(|(from, _)| {
                *from != file
                    && (sees_test_tree(&f.path) || !in_test_tree(&self.files[*from as usize].path))
            });
            let Some(scan) = &f.scan else {
                if names.any(|(_, t)| may_name(f.guess.as_deref(), &t.name)) {
                    out.push(self.graph.module(file));
                }
                continue;
            };
            let own = scan.package.as_deref().unwrap_or("");
            let named: Vec<&RemovedType> = names
                .map(|(_, t)| t)
                .filter(|t| t.package.as_deref().map_or(true, |p| p == own))
                .filter(|t| {
                    let has = |refs: &[String]| refs.binary_search(&t.name).is_ok();
                    has(&scan.module_refs)
                        || scan.symbols.iter().any(|s| has(&s.refs))
                        || scan.imports.iter().any(|i| match i {
                            Import::Named { spec, .. }
                            | Import::Star { spec }
                            | Import::Opaque { spec } => spec.split('.').any(|s| s == t.name),
                            _ => false,
                        })
                })
                .collect();
            if named.is_empty() {
                continue;
            }
            // Edited since the map was built, if it can't be read now.
            let src = read_small_file(&self.root.join(&f.path));
            let parsed = src.as_deref().and_then(|src| {
                let parsed = crate::parse::parse_with_tree(f.lang, src).ok()?;
                Some((src, parsed.tree))
            });
            let Some((src, tree)) = parsed else {
                self.graph.whole(file, out);
                continue;
            };
            for t in named {
                for owner in users(tree.root_node(), src, t.package.as_deref(), &t.name) {
                    match owner.map_or(Some(self.graph.module(file)), |o| self.graph.node(file, &o))
                    {
                        Some(node) => out.push(node),
                        None => self.graph.whole(file, out),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{diff_entities, ChangedEntity, TestMap};
    use super::RemovedType;
    use crate::test_support::TempDir;

    const MAIN: &str = "src/main/java/a";
    const GONE: &str = "class Gone { static int r() { return 2; } }\n";
    const OTHER: &str = "class Other {}\n";

    /// A test class of package `a` with `body`.
    fn test(name: &str, body: &str) -> (String, String) {
        let text = format!(
            "package a;\nimport org.junit.jupiter.api.Test;\nclass {name} {{\n  @Test void t() {{ {body} }}\n}}\n"
        );
        (format!("src/test/java/a/{name}.java"), text)
    }

    fn file(path: &str, text: impl Into<String>) -> (String, String) {
        (path.to_string(), text.into())
    }

    fn build(files: &[(String, String)]) -> (TempDir, TestMap) {
        let dir = TempDir::new("verify-java-types");
        for (path, text) in files {
            let full = dir.path().join(path);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(full, text).unwrap();
        }
        let map = TestMap::build(dir.path(), None).unwrap();
        (dir, map)
    }

    fn names(map: &TestMap, changes: &[ChangedEntity]) -> Vec<String> {
        let tests = map.affected(changes).tests.into_iter();
        let mut names: Vec<String> = tests
            .map(|t| t.path.rsplit('/').next().unwrap().replace(".java", ""))
            .collect();
        names.sort();
        // What is selected is also explained.
        let mut explained: Vec<String> = changes
            .iter()
            .flat_map(|c| map.explain_all(c))
            .map(|e| e.test.path.rsplit('/').next().unwrap().replace(".java", ""))
            .collect();
        explained.sort();
        explained.dedup();
        assert_eq!(names, explained);
        names
    }

    /// The tests selected when `path` goes from `old` to `new` among `files`.
    fn select(path: &str, old: &str, new: &str, files: &[(String, String)]) -> Vec<String> {
        let mut all = files.to_vec();
        all.push(file(path, new));
        let (_dir, map) = build(&all);
        names(&map, &diff_entities(path, old, new))
    }

    /// `Gone` goes from a file of package `a` that keeps `Other`.
    fn without_gone(files: &[(String, String)]) -> Vec<String> {
        select(
            &format!("{MAIN}/Types.java"),
            &format!("package a;\n{GONE}{OTHER}"),
            &format!("package a;\n{OTHER}"),
            files,
        )
    }

    #[test]
    fn a_deleted_type_selects_its_package() {
        for gone in [
            GONE,
            "interface Gone { int R = 1; }\n",
            "enum Gone { R }\n",
            "record Gone(int r) {}\n",
            "@interface Gone {}\n",
        ] {
            let got = select(
                &format!("{MAIN}/Types.java"),
                &format!("package a;\n{gone}{OTHER}"),
                &format!("package a;\n{OTHER}"),
                &[
                    test("DirectTest", "Gone.r();"),
                    file(
                        "src/main/java/a/User.java",
                        "package a;\npublic class User { static int r() { return Gone.r(); } }\n",
                    ),
                    test("ThroughTest", "User.r();"),
                    test("OtherTest", "new Other();"),
                    test("FreeTest", "assert true;"),
                ],
            );
            // Two types in one file: the users of the one that stays are
            // selected as before, the file as a whole having changed.
            assert_eq!(got, ["DirectTest", "OtherTest", "ThroughTest"], "{gone}");
        }
    }

    #[test]
    fn a_renamed_type_selects_the_users_of_the_old_name() {
        let path = format!("{MAIN}/Gone.java");
        let old = "package a;\npublic class Gone { }\n";
        let files = [
            test("OldTest", "new Gone();"),
            test("NewTest", "new Fresh();"),
            test("FreeTest", "assert true;"),
        ];
        let new = "package a;\npublic class Fresh { }\n";
        assert_eq!(select(&path, old, new, &files), ["NewTest", "OldTest"]);
        // Now nested, so no type of the package any more; with an import, or
        // a comment, that also changes the top-level code.
        for new in [
            "package a;\nclass Other { static class Gone { } }\n",
            "package a;\nimport java.util.List;\nclass Other { }\n",
            "package a;\n// Nothing.\n",
        ] {
            assert_eq!(select(&path, old, new, &files), ["OldTest"], "{new}");
        }
        // Another kind of type of the same name is still there: only an edit.
        let new = "package a;\npublic interface Gone { }\n";
        let changes = diff_entities(&path, old, new);
        assert!(changes.iter().all(|c| c.removed_types.is_empty()));
    }

    #[test]
    fn every_way_to_name_the_type_counts() {
        for body in [
            "Gone g = null;",
            "java.util.List<Gone> l = null;",
            "Object o = Gone.class;",
            "Runnable r = Gone::r;",
            "a.Gone.r();",
            "a . Gone x = null;",
            "Gone.In.x();",
            "Object o = (Gone[]) null;",
            // Hidden only after it, or only inside another type.
            "Gone.r(); class Gone {}",
            "class L { class Gone {} } Gone.r();",
            "class L<Gone> {} Gone.r();",
            // `b.Gone` written out hides nothing.
            "b.Gone.r(); Gone.r();",
        ] {
            assert_eq!(
                without_gone(&[test("ATest", body), test("FreeTest", "assert true;")]),
                ["ATest"],
                "{body}"
            );
        }
        for (what, text) in [
            (
                "a supertype",
                "class ATest extends Gone { @Test void t() {} class Gone {} }",
            ),
            ("an annotation", "@Gone class ATest { @Test void t() {} }"),
            (
                "an import of the type",
                "import a.Gone;\nclass ATest { @Test void t() {} }",
            ),
            (
                "an import from it",
                "import static a.Gone.r;\nclass ATest { @Test void t() {} }",
            ),
            (
                "all of it",
                "import static a.Gone.*;\nclass ATest { @Test void t() {} }",
            ),
            (
                "a wildcard hides nothing",
                "import b.*;\nclass ATest { @Test void t() { Gone.r(); } }",
            ),
        ] {
            let text = format!("package a;\nimport org.junit.Test;\n{text}\n");
            let files = [
                file("src/test/java/a/ATest.java", text),
                test("FreeTest", ""),
            ];
            assert_eq!(without_gone(&files), ["ATest"], "{what}");
        }
    }

    #[test]
    fn a_name_that_stands_for_something_else_does_not_count() {
        for body in [
            "class Gone { } new Gone();",
            "b.Gone.r();",
            "Other.Gone.r();",
            "this.Gone = 1;",
        ] {
            let files = [test("ATest", body), test("SeenTest", "Gone.r();")];
            let got = without_gone(&files);
            // `ATest` reaches the file through `Other` alone.
            let want: &[&str] = if body.contains("Other") {
                &["ATest", "SeenTest"]
            } else {
                &["SeenTest"]
            };
            assert_eq!(got, want, "{body}");
        }
        for (what, text) in [
            (
                "an import",
                "import b.Gone;\nclass ATest { @Test void t() { Gone.r(); } }",
            ),
            (
                "a nested type",
                "class ATest { Gone g; @Test void t() { Gone.r(); } static class Gone {} }",
            ),
            (
                "one in an enum",
                "enum ATest { X; Gone g; @Test void t() {} static class Gone {} }",
            ),
            (
                "a type parameter",
                "class ATest<Gone> { Gone g; @Test void t() {} }",
            ),
            (
                "one of a method",
                "class ATest { @Test <Gone> Gone t() { return null; } }",
            ),
        ] {
            let text = format!("package a;\nimport org.junit.Test;\n{text}\n");
            let files = [
                file("src/test/java/a/ATest.java", text),
                test("SeenTest", "Gone.r();"),
            ];
            assert_eq!(without_gone(&files), ["SeenTest"], "{what}");
        }
    }

    #[test]
    fn only_code_of_the_package_that_sees_the_type_counts() {
        let elsewhere = |package: &str, path: &str| {
            file(
                path,
                format!("package {package};\nimport org.junit.Test;\nclass BTest {{ @Test void t() {{ new Gone(); }} }}\n"),
            )
        };
        let b = [
            file(
                "src/main/java/b/Gone.java",
                "package b;\npublic class Gone {}\n",
            ),
            elsewhere("b", "src/test/java/b/BTest.java"),
            test("ATest", "new Gone();"),
        ];
        assert_eq!(without_gone(&b), ["ATest"]);
        // `a.b` is another package than `a`.
        let nested = [
            elsewhere("a.b", "src/test/java/a/b/BTest.java"),
            test("ATest", "new Gone();"),
        ];
        assert_eq!(without_gone(&nested), ["ATest"]);
        // Any source root of the package.
        let root = [elsewhere("a", "src/integrationTest/java/a/BTest.java")];
        assert_eq!(without_gone(&root), ["BTest"]);
        // Main code doesn't see a type of the tests.
        let files = [
            file(
                "src/main/java/a/User.java",
                "package a;\nclass User { Gone g; }\n",
            ),
            test("UserTest", "new User();"),
            test("ATest", "new Gone();"),
        ];
        let got = select(
            "src/test/java/a/Types.java",
            &format!("package a;\n{GONE}{OTHER}"),
            &format!("package a;\n{OTHER}"),
            &files,
        );
        assert_eq!(got, ["ATest"]);
        // Any other source set may use the output of the tests.
        let files = [
            root[0].clone(),
            test("ATest", "new Gone();"),
            files[0].clone(),
        ];
        let got = select(
            "src/test/java/a/Types.java",
            &format!("package a;\n{GONE}{OTHER}"),
            &format!("package a;\n{OTHER}"),
            &files,
        );
        assert_eq!(got, ["ATest", "BTest"]);
        // The default package.
        let got = select(
            "src/main/java/Types.java",
            &format!("{GONE}{OTHER}"),
            OTHER,
            &[
                file(
                    "src/test/java/DTest.java",
                    "import org.junit.Test;\nclass DTest { @Test void t() { Gone.r(); } }\n",
                ),
                test("ATest", "new Gone();"),
            ],
        );
        assert_eq!(got, ["DTest"]);
    }

    #[test]
    fn every_source_set_but_main_sees_the_classes_of_the_tests() {
        let types = |body: &str| {
            format!("package a;\nclass Gone {{ static int r() {{ return {body}; }} }}\n{OTHER}")
        };
        let user = |path: &str, class: &str, body: &str| {
            file(
                path,
                format!("package a;\nimport org.junit.Test;\nclass {class} {{ @Test void t() {{ {body} }} }}\n"),
            )
        };
        for module in ["", "m/"] {
            let files = [
                user(
                    &format!("{module}src/integrationTest/java/a/ITest.java"),
                    "ITest",
                    "Gone.r();",
                ),
                user(
                    &format!("{module}src/it/java/a/OtherIT.java"),
                    "OtherIT",
                    "Gone.r();",
                ),
                user(
                    &format!("{module}src/it/java/a/FreeIT.java"),
                    "FreeIT",
                    "new Other();",
                ),
                user(
                    &format!("{module}src/test/java/a/DirectTest.java"),
                    "DirectTest",
                    "Gone.r();",
                ),
                file(
                    &format!("{module}src/main/java/a/User.java"),
                    "package a;\nclass User { static int u() { return Gone.r(); } }\n",
                ),
                user(
                    &format!("{module}src/test/java/a/UserTest.java"),
                    "UserTest",
                    "User.u();",
                ),
            ];
            // `User` can't mean the `Gone` of the tests.
            let path = format!("{module}src/test/java/a/Types.java");
            let got = select(&path, &types("1"), &types("2"), &files);
            assert_eq!(got, ["DirectTest", "ITest", "OtherIT"], "{path}");
            // What the tests see of main code stays as it was.
            let path = format!("{module}src/main/java/a/Types.java");
            let got = select(&path, &types("1"), &types("2"), &files);
            assert_eq!(
                got,
                ["DirectTest", "ITest", "OtherIT", "UserTest"],
                "{path}"
            );
        }
    }

    #[test]
    fn a_type_that_changed_package_is_gone_from_the_old_one() {
        let old = format!("package a;\n{GONE}");
        let files = [
            test("ATest", "new Gone();"),
            test("FreeTest", "assert true;"),
        ];
        for new in [format!("package b;\n{GONE}"), GONE.to_string()] {
            let got = select(&format!("{MAIN}/Gone.java"), &old, &new, &files);
            assert_eq!(got, ["ATest"], "{new}");
            // The entities other commands read are what they were.
            let changes = diff_entities(&format!("{MAIN}/Gone.java"), &old, &new);
            let entities: Vec<_> = changes.iter().map(|c| c.entity.as_deref()).collect();
            assert_eq!(entities, [Some("package")], "{new}");
        }
    }

    #[test]
    fn without_a_package_every_file_that_names_the_type_counts() {
        let b = file(
            "src/test/java/b/BTest.java",
            "package b;\nimport c.Gone;\nimport org.junit.Test;\nclass BTest { @Test void t() { new Gone(); } }\n",
        );
        let files = [
            b,
            test("ATest", "new Gone();"),
            test("FreeTest", "assert true;"),
        ];
        // The old version doesn't parse.
        let path = format!("{MAIN}/Types.java");
        let old = format!("package a;\n{GONE}{OTHER} class {{\n");
        let new = format!("package a;\n{OTHER}");
        let changes = diff_entities(&path, &old, &new);
        let gone = RemovedType {
            package: None,
            name: "Gone".into(),
        };
        assert_eq!(changes[0].removed_types, [gone]);
        assert_eq!(select(&path, &old, &new, &files), ["ATest", "BTest"]);
    }

    /// A caller that has only the name: the file's own package.
    #[test]
    fn a_name_alone_is_looked_up_in_the_package_of_its_file() {
        let path = format!("{MAIN}/Types.java");
        let (_dir, map) = build(&[
            file(&path, format!("package a;\n{OTHER}")),
            test("ATest", "new Gone();"),
            file(
                "src/test/java/b/BTest.java",
                "package b;\nimport org.junit.Test;\nclass BTest { @Test void t() { new Gone(); } }\n",
            ),
        ]);
        for name in ["Gone", "Gone.r"] {
            assert_eq!(
                names(&map, &[ChangedEntity::entity(&path, name)]),
                ["ATest"]
            );
        }
        let change = ChangedEntity::entity(&path, "Gone");
        let hops = map.explain(&change, "src/test/java/a/ATest.java").unwrap();
        let hops: Vec<_> = hops.iter().map(|h| h.entity.as_deref()).collect();
        assert_eq!(hops, [Some("Gone"), Some("ATest")]);
    }

    /// What can't be parsed may use the type it names.
    #[test]
    fn an_unparsed_file_that_names_the_type_counts() {
        let broken = |name: &str, body: &str| {
            let (path, text) = test(name, body);
            (path, format!("{text}class {{\n"))
        };
        let files = [
            broken("NamesTest", "Gone.r();"),
            broken("FreeTest", "assert true;"),
        ];
        assert_eq!(without_gone(&files), ["NamesTest"]);
    }
}
