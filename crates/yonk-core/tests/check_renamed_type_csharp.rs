//! One side renames a C# type, and the other adds code that uses the old name
//! in a file that may never have had it: each file merges clean, and the result
//! doesn't compile. In dotnet/efcore (merge b6afc5172726) `TestEnvironment`
//! became `SqlServerTestEnvironment`, and a test added on a release branch
//! still had the old name.

use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

const OLD: &str = "namespace Acme.Testing;\n\npublic static class TestEnvironment\n{\n    public static bool IsCI => true;\n    public static bool IsAzure => false;\n}\n";

/// A file with a method that `body` is the code of.
fn user(head: &str, body: &str) -> String {
    format!("{head}class JsonTest\n{{\n    void F()\n    {{\n{body}    }}\n}}\n")
}

/// The merge: each file's path with its text in base, in the side that renames,
/// and in the side that adds code. What only one side changed is taken.
struct Merge {
    files: Vec<(&'static str, [String; 3])>,
    /// Files that neither side changed.
    unchanged: Vec<(&'static str, String)>,
}

/// The type is renamed from `old` to `new`, by a file of another name, and
/// `head` and `line` are of a file that gets the line `line`.
fn rename(old: &str, new: &str, head: &str, line: &str) -> Merge {
    let none = String::new;
    let before = user(head, "        Run();\n");
    let after = user(head, &format!("        Run();\n        {line}\n"));
    Merge {
        files: vec![
            (
                "test/Env/TestEnvironment.cs",
                [old.into(), none(), old.into()],
            ),
            ("test/Env/SqlEnvironment.cs", [none(), new.into(), none()]),
            ("test/Query/JsonTest.cs", [before.clone(), before, after]),
        ],
        unchanged: Vec::new(),
    }
}

fn renamed() -> String {
    OLD.replace("TestEnvironment", "SqlEnvironment")
        .replace("IsCI => true", "IsCI => false")
}

const FULL: &str = "if (Acme.Testing.TestEnvironment.IsAzure) Skip();";
const BARE: &str = "if (TestEnvironment.IsAzure) Skip();";

struct Repo<'a>(&'a [(&'static str, String)]);

impl RepoFiles for Repo<'_> {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let of = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
        let paths = self.0.iter().map(|(path, _)| path.to_string());
        // Our tree still has the file that theirs renamed.
        let paths = paths.chain(["test/Env/TestEnvironment.cs".to_string()]);
        Some(paths.filter(|p| names.contains(&of(p))).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths.iter().map(|p| Some(text(p)?.1.clone())).collect()
    }
}

impl Merge {
    /// What the check finds, with the renaming side as ours and as theirs.
    fn check(&self) -> [Vec<Finding>; 2] {
        [false, true].map(|by_theirs| {
            let versions: Vec<FileVersions> = self
                .files
                .iter()
                .map(|(path, [base, renamer, user])| {
                    for text in [base, renamer, user] {
                        let lang = yonk_core::Language::from_path(path.as_ref()).unwrap();
                        assert_eq!(lang.name(), "csharp");
                        assert!(yonk_core::parse::parse_entities(lang, text).is_ok());
                    }
                    let merged = if renamer == base { user } else { renamer };
                    let (ours, theirs) = match by_theirs {
                        true => (user, renamer),
                        false => (renamer, user),
                    };
                    FileVersions {
                        path,
                        base,
                        ours,
                        theirs,
                        merged,
                    }
                })
                .collect();
            let found = check_merge_in(&versions, &Repo(&self.unchanged));
            if self.unchanged.is_empty() {
                assert_eq!(check_merge(&versions), found);
            }
            found
        })
    }

    #[track_caller]
    fn finds(&self, name: &str) {
        for (found, side) in self.check().iter().zip([MergeSide::Ours, MergeSide::Theirs]) {
            let [f] = &found[..] else {
                panic!("{name}: {found:#?}");
            };
            assert_eq!(f.kind, FindingKind::BrokenReference, "{name}");
            assert_eq!(f.symbol, "TestEnvironment", "{name}");
            assert_eq!(f.path.as_deref(), Some("test/Query/JsonTest.cs"), "{name}");
            assert_eq!(f.side, Some(side), "{name}");
            assert!(f.message.contains("`SqlEnvironment`"), "{name}: {f}");
        }
    }

    #[track_caller]
    fn silent(&self, name: &str) {
        for found in self.check() {
            assert!(found.is_empty(), "{name}: {found:#?}");
        }
    }
}

#[test]
fn a_new_use_of_the_old_name_is_found() {
    for (head, line) in [
        ("namespace Acme.Query;\n\n", FULL),
        ("", FULL),
        ("", "if (global::Acme.Testing.TestEnvironment.IsAzure) Skip();"),
        ("", "var t = typeof(Acme.Testing.TestEnvironment);"),
        ("using static Acme.Testing.TestEnvironment;\n\n", "Skip();"),
        ("namespace Acme.Testing;\n\n", BARE),
        ("namespace Acme.Testing.Json;\n\n", BARE),
        ("using Acme.Testing;\n\nnamespace Acme.Query;\n\n", BARE),
        ("using Acme.Testing;\n\n", "TestEnvironment e = Make();"),
        ("using Acme.Testing;\n\n", "var e = new TestEnvironment();"),
        ("using Acme.Testing;\n\n", "var e = new List<TestEnvironment>();"),
    ] {
        let mut m = rename(OLD, &renamed(), head, line);
        if head.contains("static") {
            // The line that matters is the directive.
            m.files[2].1[0] = user("", "        Run();\n");
            m.files[2].1[1] = m.files[2].1[0].clone();
        }
        m.finds(&format!("{head}{line}"));
    }
}

#[test]
fn a_rename_within_the_file_is_found() {
    let mut m = rename(OLD, &renamed(), "", FULL);
    m.files.remove(1);
    m.files[0].1[1] = renamed();
    m.finds("same file");
}

#[test]
fn a_type_without_members_is_found_by_its_text() {
    let old = "namespace Acme.Testing\n{\n    public enum TestEnvironment { Local, Azure }\n}\n";
    let new = old.replace("TestEnvironment", "SqlEnvironment");
    let line = "Run(Acme.Testing.TestEnvironment.Azure);";
    rename(old, &new, "", line).finds("enum");
    let other = new.replace("Azure", "Cloud");
    rename(old, &other, "", line).silent("another enum");
}

#[test]
fn each_of_two_types_of_the_name_must_be_renamed() {
    let second = OLD.replace("IsAzure", "IsCosmos").replace("IsCI", "IsLinux");
    let mut m = rename(OLD, &renamed(), "", FULL);
    let new = second.replace("TestEnvironment", "CosmosEnvironment");
    let none = String::new;
    let cosmos = "test/Cosmos/TestEnvironment.cs";
    m.files.push((cosmos, [second.clone(), none(), second.clone()]));
    m.silent("the second is only gone");
    m.files.push(("test/Cosmos/CosmosEnvironment.cs", [none(), new, none()]));
    m.finds("both renamed");
}

#[test]
fn a_type_that_may_still_be_there_is_not_reported() {
    let new = renamed();
    let full = || rename(OLD, &new, "", FULL);
    let bare = |head: &str| rename(OLD, &new, head, BARE);

    rename(OLD, "", "", FULL).silent("only gone: a package may have it");
    let unlike = new.replace("IsAzure", "IsSql").replace("IsCI", "IsLinux");
    rename(OLD, &unlike, "", FULL).silent("another new type");
    let moved = OLD.replace("Acme.Testing", "Acme.Other");
    rename(OLD, &moved, "using Acme.Testing;\n\n", BARE).silent("moved");
    let kept = format!("{new}\npublic static class TestEnvironment {{ }}\n");
    rename(OLD, &kept, "", FULL).silent("the old name stays");
    let partial = OLD.replace("static class", "static partial class");
    rename(&partial, &new, "", FULL).silent("partial");

    // Another project's type of the same full name.
    let mut m = full();
    m.unchanged = vec![("tools/TestEnvironment.cs", OLD.to_string())];
    m.silent("in an unchanged file");
    m.unchanged = vec![("tools/TestEnvironment.cs", "class {{{ TestEnvironment".into())];
    m.silent("in a file that can't be read");
    m.unchanged = vec![(
        "tools/TestEnvironment.cs",
        OLD.replace("Acme.Testing", "Acme.Tools"),
    )];
    m.finds("in another namespace");

    let mut m = full();
    let used = user("", &format!("        {FULL}\n"));
    m.files.push(("test/Old.cs", [String::new(), used, String::new()]));
    m.silent("the side still uses it");

    // `C` alone may be something else.
    bare("").silent("the namespace isn't in sight");
    bare("namespace Acme;\n\n").silent("the namespace is further in");
    bare("using TestEnvironment = Other.Thing;\nusing Acme.Testing;\n\n").silent("an alias");
    let mut m = bare("using Acme.Testing;\n\nnamespace Acme.Tools.Json;\n\n");
    m.unchanged = vec![(
        "tools/TestEnvironment.cs",
        OLD.replace("Acme.Testing", "Acme.Tools"),
    )];
    m.silent("a nearer type in an unchanged file");
    let line = "Thing TestEnvironment = Make(); TestEnvironment.Run();";
    rename(OLD, &new, "using Acme.Testing;\n\n", line).silent("a variable");
    let line = "other.TestEnvironment.Run();";
    rename(OLD, &new, "using Acme.Testing;\n\n", line).silent("a member of something else");
}

#[test]
fn a_use_that_no_side_added_to_the_merge_is_not_reported() {
    let comment = "// See Acme.Testing.TestEnvironment.";
    rename(OLD, &renamed(), "", comment).silent("a comment");
    let text = "Log(\"Acme.Testing.TestEnvironment\");";
    rename(OLD, &renamed(), "", text).silent("a string");
    let hidden = format!("\n#if OLD\n        {FULL}\n#endif\n");
    rename(OLD, &renamed(), "", &hidden).silent("#if");
}
