//! Bead yonk-1lp83.346: one side lets the function `load` return `undefined`,
//! and the other adds `const v = load(); v.length`. Git merges both cleanly.
//! Every case checks git's own merged text, with the changing side on either
//! side, in a repository with a `tsconfig.json`.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const STRICT: &str = r#"{"compilerOptions":{"strict":true}}"#;

const LOAD: &str = "export function load(): string {\n  return 'a';\n}\n";
const LOAD_AFTER: &str =
    "export function load(): string | undefined {\n  return undefined;\n}\n";
const USES_LOAD: &str = "import { load } from './a';\n\nexport const z = load;\n";
const G: &str = "\nexport function g(): number {\n  const v = load();\n  return v.length;\n}\n";

/// The unchanged files of a repository.
struct Repo(Vec<(String, String)>);

impl Repo {
    fn with(files: &[(&str, &str)]) -> Self {
        let own = |(p, t): &(&str, &str)| (p.to_string(), t.to_string());
        Repo(files.iter().map(own).collect())
    }

    fn strict() -> Self {
        Repo::with(&[("tsconfig.json", STRICT)])
    }
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let named = |p: &String| names.iter().any(|n| p.rsplit('/').next() == Some(n));
        let paths = self.0.iter().map(|(p, _)| p.clone());
        Some(paths.filter(named).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        let read = paths.iter().map(|p| text(p).map(|(_, t)| t.clone()));
        read.collect()
    }
}

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    // Git has nothing to decide; most files here change on one side only.
    if ours == base || ours == theirs {
        return theirs.to_string();
    }
    if theirs == base {
        return ours.to_string();
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-nullable-ecma-variable-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(output.status.code(), Some(0), "git conflicts:\n{base}");
    String::from_utf8(output.stdout).unwrap()
}

/// One file: base, the side that changes the type, the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    making: String,
    using: String,
}

fn file(path: &'static str, base: &str, making: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        making: making.to_string(),
        using: using.to_string(),
    }
}

/// `a.ts`, where `load` changes, and `b.ts`, which the other side makes `after`.
fn edit(before: &str, after: &str) -> Vec<File> {
    vec![
        file("a.ts", LOAD, LOAD_AFTER, LOAD),
        file("b.ts", before, before, after),
    ]
}

/// The other side adds `added` to `b.ts`; it starts on line 5.
fn add(added: &str) -> Vec<File> {
    edit(USES_LOAD, &format!("{USES_LOAD}\n{added}\n"))
}

/// The source of a function in `b.ts` with this body, which starts on line 6.
fn function(statements: &str) -> String {
    format!("export function g(o: any) {{\n  {statements}\n}}")
}

fn body(statements: &str) -> Vec<File> {
    add(&function(statements))
}

fn check(files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let sides: Vec<_> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.making, &f.using),
                MergeSide::Theirs => (&f.using, &f.making),
            };
            (ours, theirs, git_merge(&f.base, ours, theirs))
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs, merged))| FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// Exactly one finding in the file at `path`, in both orders. `made` is the new
/// return type and `added` the end of the message.
fn assert_message(files: &[File], path: &str, made: &str, added: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check(files, side, Some(&Repo::strict()));
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        assert_eq!(f.symbol, "load", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `load` return `{made}`, but {y} added {added}");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_broken(files: &[File], added: &str) {
    assert_message(files, "b.ts", "string | undefined", added);
}

fn assert_silent_in(files: &[File], repo: &Repo) {
    for side in SIDES {
        let found = check(files, side, Some(repo));
        let what: String = files
            .iter()
            .flat_map(|f| [f.making.as_str(), f.using.as_str()])
            .collect();
        assert!(found.is_empty(), "({side:?}) {found:?}\n{what}");
    }
}

fn assert_silent(files: &[File]) {
    assert_silent_in(files, &Repo::strict());
}

#[test]
fn the_case_of_the_bead_is_reported() {
    let files = edit(USES_LOAD, &format!("{USES_LOAD}{G}"));
    assert_broken(&files, "`v.length` of `const v = load()` (line 7)");
}

#[test]
fn other_reads_are_reported() {
    for (statements, added) in [
        ("const v = load();\n  return v.trim();", "`v.trim` of `const v = load()` (line 7)"),
        ("const v = load();\n  return (v).length;", "`(v).length` of `const v = load()` (line 7)"),
        ("const v = (load());\n  return v.length;", "`v.length` of `const v = (load())` (line 7)"),
        ("const a = 1, v = load();\n  return v.length + a;", "`v.length` of `const v = load()` (line 7)"),
        ("const v = load();\n  return () => v.length;", "`v.length` of `const v = load()` (line 7)"),
        ("const v = load();\n  o(v.length);\n  return v.length;", "`v.length` of `const v = load()` (line 7)"),
        ("const v = load();\n  o(v.length);\n  return v ? 1 : 0;", "`v.length` of `const v = load()` (line 7)"),
        ("if (o) {\n    const v = load();\n    o(v.length);\n  }", "`v.length` of `const v = load()` (line 8)"),
        ("const v = load();\n  for (let i = 0; i < 3; i++) o(v.length);", "`v.length` of `const v = load()` (line 7)"),
        // A direct use is named first.
        ("const v = load();\n  o(v.length);\n  return load().length;", "`load().length`"),
    ] {
        assert_broken(&body(statements), added);
    }
}

#[test]
fn reads_at_the_top_level_are_reported() {
    for declared in ["const v", "export const v"] {
        let files = add(&format!("{declared} = load();\nexport const n = v.length;"));
        assert_broken(&files, "`v.length` of `const v = load()` (line 6)");
    }
}

#[test]
fn null_aliases_and_the_same_file_are_reported() {
    let after = "export function load(): string | null {\n  return null;\n}\n";
    let mut files = add(&function("const v = load();\n  return v.length;"));
    files[0] = file("a.ts", LOAD, after, LOAD);
    let added = "`v.length` of `const v = load()` (line 7)";
    assert_message(&files, "b.ts", "string | null", added);

    let user = "import { load as get } from './a';\n\nexport const z = get;\n";
    let using = format!("{user}\n{}\n", function("const v = get();\n  return v.length;"));
    assert_broken(&edit(user, &using), "`v.length` of `const v = get()` (line 7)");

    let pad = "\nfunction pad() {\n  one();\n  two();\n}\n";
    let own = file(
        "a.ts",
        &format!("{LOAD}{pad}"),
        &format!("{LOAD_AFTER}{pad}"),
        &format!("{LOAD}{pad}{G}"),
    );
    let added = "`v.length` of `const v = load()` (line 12)";
    assert_message(&[own], "a.ts", "string | undefined", added);
}

#[test]
fn old_reads_of_a_new_value_are_reported() {
    let user = |value: &str| {
        let g = function(&format!("const v = {value}();\n  return v.length;"));
        format!("{USES_LOAD}const other = () => 'b';\n{g}\n")
    };
    let files = edit(&user("other"), &user("load"));
    assert_broken(&files, "`v.length` of `const v = load()` (line 7)");
}

#[test]
fn a_new_direct_use_in_place_of_a_checked_variable_is_reported() {
    let user = |statements: &str| format!("{USES_LOAD}\n{}\n", function(statements));
    let files = edit(
        &user("const v = load();\n  if (!v) return 0;\n  return v.length;"),
        &user("return load().length;"),
    );
    assert_broken(&files, "`load().length`");
}

#[test]
fn checked_reads_are_silent() {
    for statements in [
        "if (v) {\n    return v.length;\n  }",
        "if (!v) return 0;\n  return v.length;",
        "if (v === undefined) return 0;\n  return v.length;",
        "return v?.length;",
        "v?.trim();\n  return v.length;",
        "return v!.length;",
        "v!.trim();\n  return v.length;",
        "return v && v.length;",
        "return v ? v.length : 0;",
        "ok(v);\n  return v.length;",
        "const w = v;\n  return v.length;",
        "const { length } = v;\n  return v.length;",
        "return v[0];",
        "return v;",
        // Broken, but the module never judges a condition.
        "if (v.length) return 1;",
        "for (let i = 0; ; i += v.length) {\n    if (!v) break;\n  }",
    ] {
        assert_silent(&body(&format!("const v = load();\n  {statements}")));
    }
}

#[test]
fn other_variables_are_silent() {
    for statements in [
        "let v = load();\n  return v.length;",
        "var v = load();\n  return v.length;",
        "const v: string = load();\n  return v.length;",
        "const v: any = load();\n  return v.length;",
        "const v = load()!;\n  return v.length;",
        "const v = load() ?? '';\n  return v.length;",
        "const v = load() as string;\n  return v.length;",
        "const v = o || load();\n  return v.length;",
        "const v = load;\n  return v.length;",
        "const v = [load()];\n  return v.length;",
        "const { v } = load() as any;\n  return v.length;",
        // Shadowed.
        "const v = load();\n  return o.map((v: any) => v.length);",
        "const v = load();\n  {\n    const v = 'b';\n    o(v.length);\n  }",
        "const load = () => 'b';\n  const v = load();\n  return v.length;",
        // Mentioned before the declaration.
        "o(() => v.length);\n  const v = load();\n  return v.length;",
        // Not in a block of its own.
        "for (const v = load(); ; ) o(v.length);",
        "switch (o) {\n    case 1:\n      const v = load();\n      return v.length;\n  }",
    ] {
        assert_silent(&body(statements));
    }
    let added = "export async function g() {\n  const v = await load();\n  return v.length;\n}";
    assert_silent(&add(added));
}

#[test]
fn projects_without_type_errors_are_silent() {
    let files = edit(USES_LOAD, &format!("{USES_LOAD}{G}"));
    for config in [
        None,
        Some("{}"),
        Some(r#"{"compilerOptions":{"strict":false}}"#),
        Some(r#"{"compilerOptions":{"strictNullChecks":false}}"#),
        Some(r#"{"compilerOptions":{"strict":true,"strictNullChecks":false}}"#),
    ] {
        let repo: Vec<_> = config.map(|text| ("tsconfig.json", text)).into_iter().collect();
        assert_silent_in(&files, &Repo::with(&repo));
    }
    // The merge driver has no repository.
    for side in SIDES {
        assert_eq!(check(&files, side, None), []);
    }
    let read = |comment: &str| {
        body(&format!("const v = load();\n  {comment}\n  return v.length;"))
    };
    assert_broken(&read("// a"), "`v.length` of `const v = load()` (line 8)");
    assert_silent(&read("// @ts-ignore"));
    assert_silent(&read("// @ts-expect-error"));
    assert_silent(&edit(USES_LOAD, &format!("// @ts-nocheck\n{USES_LOAD}{G}")));
    let javascript = "\nexport function g() {\n  const v = load();\n  return v.length;\n}\n";
    assert_silent(&[
        file("a.ts", LOAD, LOAD_AFTER, LOAD),
        file("b.js", USES_LOAD, USES_LOAD, &format!("{USES_LOAD}{javascript}")),
    ]);
}

#[test]
fn what_was_broken_or_there_before_is_silent() {
    let with = format!("{USES_LOAD}{G}");
    // The read is in the base already, and only something else is new.
    assert_silent(&edit(&with, &format!("{with}export const q = 1;\n")));
    // Both changes on one side.
    assert_silent(&[
        file("a.ts", LOAD, LOAD_AFTER, LOAD),
        file("b.ts", USES_LOAD, &with, USES_LOAD),
    ]);
    // Both sides add the read.
    assert_silent(&[
        file("a.ts", LOAD, LOAD_AFTER, LOAD),
        file("b.ts", USES_LOAD, &with, &with),
    ]);
    // The changing side has such a read of its own.
    for statements in ["return v.length;", "if (v.length) return 1;"] {
        let own = function(&format!("const v = load();\n  {statements}"));
        let mut files = edit(USES_LOAD, &with);
        files.push(file("c.ts", "", &format!("{USES_LOAD}\n{own}\n"), ""));
        assert_silent(&files);
    }
}

#[test]
fn another_declaration_of_an_old_read_is_silent() {
    let user = |declared: &str| {
        let g = function(&format!("{declared}\n  return v.length;"));
        format!("{USES_LOAD}\n{g}\n")
    };
    for before in [
        "let v = load();",
        "var v = load();",
        "const v: string = load();",
        "let v: string;\n  v = load();",
        "const v = load();\n  if (!v) return 0;",
    ] {
        assert_silent(&edit(&user(before), &user("const v = load();")));
    }
}
