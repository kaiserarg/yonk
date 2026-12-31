//! `yonk outline`, `find`, `show`, `edit`, `context`, `diff` and `verify` on
//! C# files: run the built binary on a small repository. Tests are built with
//! the C# pack (feature `csharp`). Local git only, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

/// A file-scoped namespace, a nested type, overloads, a property, an
/// indexer, an operator and expression-bodied methods.
const SHAPES: &str = r#"using System;

namespace Acme.Shapes;

public class Box<T>
{
    private int count;

    public int Count => count;

    public int this[int i] { get { return i; } }

    public static Box<T> operator +(Box<T> a, Box<T> b)
    {
        return a;
    }

    public int Add(int a) => a + 1;

    public int Add(int a, int b)
    {
        return a + b;
    }

    int Hidden() { return count; }

    private class Node
    {
        public int Twice() => 2;
    }
}

public interface IShape
{
    double Area();
}

internal record Person(string Name);
"#;

/// A block namespace.
const COUNTER: &str = r#"namespace Acme.Other
{
    public class Counter
    {
        public int Add(int a)
        {
            return Helper<int>(a);
        }

        static int Helper<T>(int a) => a;

        class Inner
        {
            public void Go() { new Counter().Add(3); }
        }
    }
}
"#;

#[test]
fn outline_lists_members_under_their_type() {
    let repo = repo("csharp-outline");
    let out = ok(&yonk(&repo.0, &["outline", "Shapes.cs", "Counter.cs"]));
    assert_eq!(
        out,
        "# Shapes.cs\n\
         imports 1-1\n\
         const namespace 3-3\n\
         class Box<> 5-31\n\
         \x20 method count 7-7\n\
         \x20 method Count 9-9\n\
         \x20 method this[] 11-11\n\
         \x20 method operator + 13-16\n\
         \x20 method Add 18-18\n\
         \x20 method Add#2 20-23\n\
         \x20 method Hidden 25-25\n\
         \x20 method Node 27-30\n\
         \x20 method Node.Twice 29-29\n\
         class IShape 33-36\n\
         \x20 method Area 35-35\n\
         class Person 38-38\n\
         # Counter.cs\n\
         const namespace Acme.Other 1-2\n\
         class namespace Acme.Other/Counter 3-16\n\
         \x20 method Add 5-8\n\
         \x20 method Helper 10-10\n\
         \x20 method Inner 12-15\n\
         \x20 method Inner.Go 14-14\n\
         const namespace Acme.Other end 17-17\n"
    );
}

#[test]
fn find_and_show_take_type_dot_member() {
    let repo = repo("csharp-show");
    let found = ok(&yonk(&repo.0, &["find", "Counter.Add", "."]));
    assert_eq!(
        found,
        "Counter.cs::namespace Acme.Other/Counter.Add  method 5-8\n"
    );
    let found = ok(&yonk(&repo.0, &["find", "Box<>.Ad?", "."]));
    assert!(
        found.contains("Shapes.cs::Box<>.Add#2  method 20-23"),
        "{found}"
    );

    for (target, first) in [
        ("Shapes.cs::Box<>.Add#2", "20-23 method Box<>.Add#2"),
        ("Shapes.cs::Box<>.Count", "9-9 method Box<>.Count"),
        ("Shapes.cs::Box<>.this[]", "11-11 method Box<>.this[]"),
        (
            "Shapes.cs::Box<>.operator +",
            "13-16 method Box<>.operator +",
        ),
        (
            "Shapes.cs::Box<>.Node.Twice",
            "29-29 method Box<>.Node.Twice",
        ),
        (
            "Counter.cs::Counter.Add",
            "5-8 method namespace Acme.Other/Counter.Add",
        ),
        (
            "Counter.cs::Counter.Inner.Go",
            "14-14 method namespace Acme.Other/Counter.Inner.Go",
        ),
        (
            "Counter.cs::namespace Acme.Other/Counter.Helper",
            "10-10 method namespace Acme.Other/Counter.Helper",
        ),
    ] {
        let out = ok(&yonk(&repo.0, &["show", target]));
        let path = target.split("::").next().unwrap();
        assert!(out.starts_with(&format!("# {path}:{first}\n")), "{out}");
    }
    // A bare name of two overloads is refused.
    let out = yonk(&repo.0, &["show", "Shapes.cs::Add"]);
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("Shapes.cs::Box<>.Add#2"), "{text}");
}

#[test]
fn edit_replaces_one_method_and_refuses_what_does_not_parse() {
    let repo = repo("csharp-edit");
    let target = "Shapes.cs::Box<>.Add#2";
    for broken in ["public int Add(int a, int b) => a +;", "int Add( {"] {
        let out = yonk(&repo.0, &["edit", "replace", target, "--text", broken]);
        assert!(!out.status.success(), "{broken}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("syntax error"), "{err}");
        assert_eq!(repo.read("Shapes.cs"), SHAPES);
    }
    let new = "public int Add(int a, int b) => a * b;";
    ok(&yonk(&repo.0, &["edit", "replace", target, "--text", new]));
    let old = "public int Add(int a, int b)\n    {\n        return a + b;\n    }";
    assert_eq!(repo.read("Shapes.cs"), SHAPES.replace(old, new));
}

#[test]
fn rename_knows_the_identifier_in_a_csharp_key() {
    let repo = repo("csharp-rename");
    ok(&yonk(
        &repo.0,
        &["edit", "rename", "Shapes.cs::Box<>", "Crate"],
    ));
    let src = repo.read("Shapes.cs");
    assert!(src.contains("public class Crate<T>"), "{src}");
    ok(&yonk(
        &repo.0,
        &[
            "edit",
            "rename",
            "Counter.cs::Counter.Helper",
            "Same",
            "--file-wide",
        ],
    ));
    let src = repo.read("Counter.cs");
    assert!(src.contains("return Same<int>(a);"), "{src}");
}

#[test]
fn context_lists_callers_of_a_generic_call() {
    let repo = repo("csharp-context");
    let out = ok(&yonk(&repo.0, &["context", "Counter.cs::Counter.Helper"]));
    assert!(
        out.contains("Counter.cs::namespace Acme.Other/Counter.Add  7: return Helper<int>(a);"),
        "{out}"
    );
    let out = ok(&yonk(&repo.0, &["context", "Counter.cs::Counter.Add"]));
    assert!(
        out.contains("Counter.cs::namespace Acme.Other/Counter.Inner.Go  14:"),
        "{out}"
    );
}

#[test]
fn diff_tells_public_members_from_private_ones() {
    let repo = repo("csharp-diff");
    // Each edit, the entity, and whether it changes the members' visibility
    // and whether the type's export.
    let cases = [
        // No modifier is private for a member.
        (
            "    int Hidden()",
            "    private int Hidden()",
            "Box<>.Hidden",
            false,
            false,
        ),
        (
            "    int Hidden()",
            "    public int Hidden()",
            "Box<>.Hidden",
            true,
            false,
        ),
        (
            "    public int Count",
            "    int Count",
            "Box<>.Count",
            true,
            false,
        ),
        (
            "    private int count;",
            "    [Obsolete(\"public\")]\n    private int count;",
            "Box<>.count",
            false,
            false,
        ),
        // But public in an interface.
        (
            "    double Area();",
            "    public double Area();",
            "IShape.Area",
            false,
            false,
        ),
        // And internal for a type.
        ("internal record", "record", "Person", false, false),
        ("internal record", "public record", "Person", false, true),
    ];
    for (from, to, name, visibility, export) in cases {
        repo.write("Shapes.cs", &SHAPES.replacen(from, to, 1));
        let out = ok(&yonk(&repo.0, &["diff", "--json"]));
        let v: Value = serde_json::from_str(&out).unwrap();
        let entities = v["files"][0]["entities"].as_array().unwrap();
        let e = entities
            .iter()
            .find(|e| e["name"] == name)
            .unwrap_or_else(|| panic!("{name}: {out}"));
        assert_eq!(e["visibility"], visibility, "{to}: {e}");
        assert_eq!(e["export"], export, "{to}: {e}");
    }
}

#[test]
fn diff_prints_and_opens_entities_by_their_readable_names() {
    let repo = repo("csharp-diff-names");
    repo.write(
        "Counter.cs",
        &COUNTER.replace("static int", "public static int"),
    );
    let out = ok(&yonk(&repo.0, &["diff"]));
    assert!(
        out.contains("~ method namespace Acme.Other/Counter.Helper +1 -1 signature,visibility"),
        "{out}"
    );
    let out = ok(&yonk(
        &repo.0,
        &["diff", "--entity", "Counter.cs::Counter.Helper"],
    ));
    assert!(
        out.starts_with("# Counter.cs::namespace Acme.Other/Counter.Helper modified"),
        "{out}"
    );
}

/// `verify` has no test map for C#: a changed `.cs` file runs the full suite
/// with a reason, beside TypeScript tests that don't reach it.
#[test]
fn verify_runs_everything_for_a_csharp_change() {
    let repo = repo("csharp-verify");
    for (path, text) in [
        ("package.json", r#"{"devDependencies":{"vitest":"1"}}"#),
        ("src/math.ts", "export const one = () => 1;\n"),
        (
            "src/math.test.ts",
            "import { one } from \"./math\";\ntest(\"one\", () => one());\n",
        ),
        ("src/other.test.ts", "test(\"other\", () => {});\n"),
    ] {
        repo.write(path, text);
    }
    repo.commit();
    let changed = COUNTER.replace("=> a;", "=> a + 1;");
    let typescript = "export const one = () => 2;\n";
    // Alone, and with a TypeScript change that selects one test file.
    for also_typescript in [false, true] {
        repo.write("Counter.cs", &changed);
        if also_typescript {
            repo.write("src/math.ts", typescript);
        }
        let out = ok(&yonk(
            &repo.0,
            &["verify", "--base", "HEAD", "--list", "--json"],
        ));
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mode"], "full", "{out}");
        let reason = v["reason"].as_str().unwrap_or_default();
        assert!(reason.contains("Counter.cs"), "{out}");
        for test in ["src/math.test.ts", "src/other.test.ts"] {
            assert!(out.contains(test), "{test}: {out}");
        }
    }
}

struct Temp(PathBuf);

impl Temp {
    fn write(&self, path: &str, text: &str) {
        let full = self.0.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn git(&self, args: &[&str]) {
        let status = Command::new("git")
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "x"]);
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The two C# files, committed.
fn repo(name: &str) -> Temp {
    let dir = std::env::temp_dir().join(format!("yonk-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let repo = Temp(dir);
    repo.write("Shapes.cs", SHAPES);
    repo.write("Counter.cs", COUNTER);
    repo.git(&["init", "-q"]);
    repo.commit();
    repo
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .output()
        .expect("yonk runs")
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "yonk failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout.clone()).unwrap()
}
