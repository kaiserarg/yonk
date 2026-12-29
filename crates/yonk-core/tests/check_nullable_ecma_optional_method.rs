//! Bead yonk-1lp83.306: one side makes the method `run` of an interface
//! optional, and the other adds a call `k.run()`. Git merges both cleanly.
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

const K: &str = "export interface K { run(): number }\n";
const K_AFTER: &str = "export interface K { run?(): number }\n";
const USES_K: &str = "import { K } from './a';\nexport type Z = K;\n";
const K_USE: &str = "export function u(k: K) { return k.run(); }";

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
        "yonk-nullable-ecma-method-{}-{}",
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

/// One file: base, the side that changes the method, the side that adds the use.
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

/// `a.ts`, which one side changes, and `b.ts`, to which the other adds `added`.
fn case(before: &str, after: &str, user: &str, added: &str) -> Vec<File> {
    vec![
        file("a.ts", before, after, before),
        file("b.ts", user, user, &format!("{user}{added}\n")),
    ]
}

fn method(added: &str) -> Vec<File> {
    case(K, K_AFTER, USES_K, added)
}

/// [`method`] of a function of `k` with this body, which starts on line 4.
fn body(statements: &str) -> Vec<File> {
    method(&format!(
        "export function u(k: K, o: any) {{\n  {statements}\n}}"
    ))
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

/// Exactly one finding in the file at `path`, in both orders.
fn assert_broken_in(files: &[File], path: &str, call: &str, line: usize) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check(files, side, Some(&Repo::strict()));
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        assert_eq!(f.symbol, "K.run", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made `K.run` optional, but {y} added `{call}` (line {line})");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_broken(files: &[File], call: &str, line: usize) {
    assert_broken_in(files, "b.ts", call, line);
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
    let base = "export const u = 0;\n";
    let using = "import { K } from './a';\n\nexport function u(k: K) { return k.run(); }\n";
    let files = [
        file("a.ts", K, K_AFTER, K),
        file("u.ts", base, base, using),
    ];
    assert_broken_in(&files, "u.ts", "k.run()", 3);
}

#[test]
fn other_declarations_are_reported() {
    let split = |m: &str| format!("export interface K {{\n  a: number;\n  {m};\n  b(): void;\n}}\n");
    for (before, after) in [
        ("run(): number", "run?(): number"),
        ("run(a?: string): any", "run?(a?: string): any"),
        ("run(): void", "run?(): void"),
        ("run()", "run?()"),
        ("run(): number | undefined", "run?(): number | undefined"),
    ] {
        assert_broken(&case(&split(before), &split(after), USES_K, K_USE), "k.run()", 3);
        let line = |m: &str| format!("export interface K {{ a: number; {m} }}\n");
        assert_broken(&case(&line(before), &line(after), USES_K, K_USE), "k.run()", 3);
    }
}

#[test]
fn other_calls_are_reported() {
    for (statements, call, line) in [
        ("return (k.run)()", "(k.run)()", 4),
        ("return k.run().toFixed()", "k.run()", 4),
        ("return k.run(o, 1)", "k.run(o, 1)", 4),
        ("k.run()", "k.run()", 4),
        ("one(k.a)\n  one(k.run())", "k.run()", 5),
        ("const g = () => k.run()\n  return g", "k.run()", 4),
        ("if (o) {\n    k.run()\n  }", "k.run()", 5),
        ("k.run()\n  if (!k.run) return", "k.run()", 4),
    ] {
        assert_broken(&body(statements), call, line);
    }
    let added = "const k: K = { run: () => 1 };\nexport const n = k.run();";
    assert_broken(&method(added), "k.run()", 4);
}

#[test]
fn aliased_imports_and_uses_in_the_same_file_are_reported() {
    let user = "import type { K as L } from './a';\nexport type Z = L;\n";
    let files = case(K, K_AFTER, user, "export const u = (k: L) => k.run();");
    assert_broken(&files, "k.run()", 3);

    let pad = "\nfunction pad() {\n  one();\n  two();\n}\n\n";
    let own = file(
        "a.ts",
        &format!("{K}{pad}"),
        &format!("{K_AFTER}{pad}"),
        &format!("{K}{pad}{K_USE}\n"),
    );
    assert_broken_in(&[own], "a.ts", "k.run()", 8);
}

#[test]
fn the_line_is_that_of_the_merged_file() {
    let user = format!("{USES_K}\nfunction pad() {{\n  one();\n  two();\n}}\n\n");
    let files = [
        file("a.ts", K, K_AFTER, K),
        file(
            "b.ts",
            &user,
            &format!("// one\n// two\n{user}"),
            &format!("{user}{K_USE}\n"),
        ),
    ];
    assert_broken(&files, "k.run()", 11);
}

#[test]
fn optional_calls_assertions_and_other_mentions_are_silent() {
    for statements in [
        "return k.run?.()",
        "return k.run!()",
        "return (k.run)!()",
        "return k?.run()",
        "return k?.run?.()",
        "return k.run",
        "return k.run.bind(k)",
        "return k.run.call(k)",
        "return k.run.length",
        "return k.run`x`",
        "return (k.run as any)()",
        "return new k.run()",
        "return o.run()",
    ] {
        assert_silent(&body(statements));
    }
}

#[test]
fn guarded_calls_are_silent() {
    for statements in [
        "if (k.run) k.run()",
        "if (k.run) {\n    return k.run()\n  }",
        "if (!k.run) return\n  return k.run()",
        "if (k.run === undefined) return\n  return k.run()",
        "if (typeof k.run === 'function') k.run()",
        "if ('run' in k && k.run) k.run()",
        "return k.run && k.run()",
        "return k.run ? k.run() : 0",
        "return !k.run || k.run()",
        "ok(k)\n  return k.run()",
        "ok(k.run)\n  return k.run()",
        "k.run = o\n  return k.run()",
        "k.run ??= o\n  return k.run()",
        "const { run } = k\n  if (!run) return\n  return k.run()",
        // Broken, but the module never judges a condition.
        "if (k.run()) one()",
    ] {
        assert_silent(&body(statements));
    }
}

#[test]
fn projects_without_strict_null_checks_are_silent() {
    let cases: &[&[(&str, &str)]] = &[
        &[],
        &[("tsconfig.json", "{}")],
        &[("tsconfig.json", r#"{"compilerOptions":{"strict":false}}"#)],
        &[(
            "tsconfig.json",
            r#"{"compilerOptions":{"strict":true,"strictNullChecks":false}}"#,
        )],
    ];
    for files in cases {
        assert_silent_in(&method(K_USE), &Repo::with(files));
    }
    // The merge driver has no repository.
    for side in SIDES {
        assert_eq!(check(&method(K_USE), side, None), []);
    }
}

#[test]
fn unclear_declarations_are_silent() {
    for (before, after) in [
        // Overloaded.
        (
            "export interface K { run(): number; run(a: string): string }",
            "export interface K { run?(): number; run?(a: string): string }",
        ),
        (
            "export interface K {\n  run(): number;\n  run(a: string): string;\n}",
            "export interface K {\n  run?(): number;\n  run?(a: string): string;\n}",
        ),
        // Generic.
        (
            "export interface K { run<T>(): T }",
            "export interface K { run?<T>(): T }",
        ),
        (
            "export interface K {\n  run<T>(): T;\n}",
            "export interface K {\n  run?<T>(): T;\n}",
        ),
        (
            "export interface K<T> { run(): number }",
            "export interface K<T> { run?(): number }",
        ),
        // Extending or extended.
        (
            "export interface K extends B { run(): number }",
            "export interface K extends B { run?(): number }",
        ),
        (
            "export interface K { run(): number }\nexport interface L extends K { a: 1 }",
            "export interface K { run?(): number }\nexport interface L extends K { a: 1 }",
        ),
        // The signature changed too.
        (
            "export interface K { run(): number }",
            "export interface K { run?(a?: string): number }",
        ),
        (
            "export interface K { run(): number }",
            "export interface K { run?(): string }",
        ),
        // It is or becomes a property.
        (
            "export interface K { run(): number }",
            "export interface K { run?: () => number }",
        ),
        (
            "export interface K { run: () => number }",
            "export interface K { run?(): number }",
        ),
        (
            "export interface K { run: () => number }",
            "export interface K { run?: () => number }",
        ),
        // It says `this`.
        (
            "export interface K { run(): this }",
            "export interface K { run?(): this }",
        ),
        // No interface.
        (
            "export class K { run(): number { return 1 } }",
            "export class K { run?(): number }",
        ),
        (
            "export type K = { run(): number }",
            "export type K = { run?(): number }",
        ),
    ] {
        let (before, after) = (format!("{before}\n"), format!("{after}\n"));
        assert_silent(&case(&before, &after, USES_K, K_USE));
    }
}

#[test]
fn unclear_names_and_receivers_are_silent() {
    for added in [
        "export function u(k?: K) { return k.run() }",
        "export function u(k: K | L) { return k.run() }",
        "export function u(k: K) { k = o; return k.run() }",
        "export function u(k: K) { return o.map((k) => k.run()) }",
        "export function u<K>(k: K) { return k.run() }",
        "export function u(k) { return k.run() }",
    ] {
        assert_silent(&method(added));
    }
    let user = "import { K } from './other';\nexport type Z = K;\n";
    assert_silent(&case(K, K_AFTER, user, K_USE));
}

#[test]
fn what_was_broken_or_there_before_is_silent() {
    let with = format!("{USES_K}{K_USE}\n");
    // The changing side has such a call of its own.
    let mut broken = method(K_USE);
    broken.push(file("c.ts", "", &with, ""));
    assert_silent(&broken);
    // The call is in the base already, and only something else is new.
    assert_silent(&[
        file("a.ts", K, K_AFTER, K),
        file("b.ts", &with, &with, &format!("{with}export const q = 1;\n")),
    ]);
    // Annotating the receiver of an old call doesn't make it new.
    let old = format!("{USES_K}export function u(k) {{ return k.run(); }}\n");
    assert_silent(&[
        file("a.ts", K, K_AFTER, K),
        file("b.ts", &old, &old, &with),
    ]);
    // Both changes on the changing side.
    assert_silent(&[
        file("a.ts", K, K_AFTER, K),
        file("b.ts", USES_K, &with, USES_K),
    ]);
    // Both sides made it optional, or it was in the base.
    assert_silent(&[
        file("a.ts", K, K_AFTER, K_AFTER),
        file("b.ts", USES_K, USES_K, &with),
    ]);
    assert_silent(&[
        file("a.ts", K_AFTER, &format!("{K_AFTER}// more\n"), K_AFTER),
        file("b.ts", USES_K, USES_K, &with),
    ]);
    for comment in ["// @ts-ignore", "// @ts-expect-error", "// @ts-nocheck"] {
        assert_silent(&method(&format!("{comment}\n{K_USE}")));
    }
}
