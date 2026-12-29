//! Bead yonk-1lp83.208: one side lets a function return `undefined` or `null`,
//! or makes an interface property optional, and the other adds a member access
//! on the value. Git merges both cleanly. Every case checks git's own merged
//! text, with the changing side on either side, in a repository with a
//! `tsconfig.json`.

use std::cell::Cell;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const STRICT: &str = r#"{ "compilerOptions": { "strict": true } }"#;

const LOAD: &str = "export function load(): string { return \"x\" }\n";
const LOAD_AFTER: &str = "export function load(): string | undefined { return undefined }\n";
const USES_LOAD: &str = "import { load } from \"./a\"\nexport const z = load\n";

const K: &str = "export interface K { s: string }\n";
const K_AFTER: &str = "export interface K { s?: string }\n";
const USES_K: &str = "import { K } from \"./a\"\nexport type Z = K\n";

const LOAD_MADE: &str = "`load` return `string | undefined`";
const K_MADE: &str = "`K.s` optional";

/// The unchanged files of a repository, and how often it was asked.
struct Repo {
    /// `None` is a file that can't be read.
    files: Vec<(String, Option<String>)>,
    no_names: bool,
    asked: Cell<usize>,
}

impl Repo {
    fn with(files: &[(&str, &str)]) -> Self {
        let own = |(p, t): &(&str, &str)| (p.to_string(), Some(t.to_string()));
        Repo {
            files: files.iter().map(own).collect(),
            no_names: false,
            asked: Cell::new(0),
        }
    }

    fn strict() -> Self {
        Repo::with(&[("tsconfig.json", STRICT)])
    }
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.asked.set(self.asked.get() + 1);
        let named = |p: &String| names.iter().any(|n| p.rsplit('/').next() == Some(n));
        let paths = self.files.iter().map(|(p, _)| p.clone());
        (!self.no_names).then(|| paths.filter(named).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.asked.set(self.asked.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        let read = paths.iter().map(|p| text(p).and_then(|(_, t)| t.clone()));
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
        "yonk-nullable-ecma-{}-{}",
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

/// `a.ts`, which one side changes, and `b.ts`, to which the other adds `added`.
fn case(before: &str, after: &str, user: &str, added: &str) -> Vec<File> {
    vec![
        file("a.ts", before, after, before),
        file("b.ts", user, user, &format!("{user}{added}\n")),
    ]
}

fn load(added: &str) -> Vec<File> {
    case(LOAD, LOAD_AFTER, USES_LOAD, added)
}

fn prop(added: &str) -> Vec<File> {
    case(K, K_AFTER, USES_K, added)
}

/// [`prop`] of a function of `k` with this body.
fn body(statements: &str) -> Vec<File> {
    prop(&format!(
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
fn assert_broken_in(files: &[File], repo: &Repo, path: &str, made: &str, access: &str) {
    for side in SIDES {
        let what = &files.last().unwrap().using;
        let found = check(files, side, Some(repo));
        assert_eq!(found.len(), 1, "({side:?}) {found:?}\n{what}");
        let f = &found[0];
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{what}");
        let symbol = made.split('`').nth(1).unwrap();
        assert_eq!(f.symbol, symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = format!("{x} made {made}, but {y} added `{access}`");
        assert_eq!(f.message, want, "{what}");
    }
}

fn assert_broken(files: &[File], made: &str, access: &str) {
    assert_broken_in(files, &Repo::strict(), "b.ts", made, access);
}

fn assert_silent_in(files: &[File], repo: &Repo) {
    for side in SIDES {
        let found = check(files, side, Some(repo));
        let what = files.iter().map(|f| f.using.as_str()).collect::<String>();
        assert!(found.is_empty(), "({side:?}) {found:?}\n{what}");
    }
}

fn assert_silent(files: &[File]) {
    assert_silent_in(files, &Repo::strict());
}

const LOAD_USE: &str = "export const n = load().length";
const K_USE: &str = "export function u(k: K) { return k.s.length }";

#[test]
fn the_cases_of_the_bead_are_reported() {
    assert_broken(&load(LOAD_USE), LOAD_MADE, "load().length");
    assert_broken(&prop(K_USE), K_MADE, "k.s.length");
}

#[test]
fn other_shapes_of_a_nullable_return_are_reported() {
    let null = "export function load(): string | null { return null }\n";
    assert_broken(
        &case(LOAD, null, USES_LOAD, LOAD_USE),
        "`load` return `string | null`",
        "load().length",
    );
    // A const arrow function, and one with a longer union.
    for (before, after, returns) in [
        (
            "export const load = (): string => \"x\"\n",
            "export const load = (): string | undefined => undefined\n",
            "string | undefined",
        ),
        (
            "export const load = function (): string { return \"x\" }\n",
            "export const load = function (): undefined | string { return undefined }\n",
            "undefined | string",
        ),
        (
            "function load(): string[] | number[] { return [] }\nexport { load }\n",
            "function load(): (string[] | number[]) | null | undefined { return null }\nexport { load }\n",
            "(string[] | number[]) | null | undefined",
        ),
        (
            "export interface R { length: number }\nexport function load(): R { return [] }\n",
            "export interface R { length: number }\nexport function load(): R | null { return null }\n",
            "R | null",
        ),
    ] {
        let made = format!("`load` return `{returns}`");
        assert_broken(&case(before, after, USES_LOAD, LOAD_USE), &made, "load().length");
    }
    for (added, access) in [
        ("export const n = load().trim()", "load().trim"),
        ("export const n = (load()).length", "(load()).length"),
        ("export const n = load().length + 1", "load().length"),
        ("export function f() { return [load().length] }", "load().length"),
        // Neither tells anything about a later call.
        ("export const m = load()\nexport const n = load().length", "load().length"),
    ] {
        assert_broken(&load(added), LOAD_MADE, access);
    }
}

#[test]
fn other_shapes_of_an_optional_property_are_reported() {
    let split = |s: &str| format!("export interface K {{\n  a: number;\n  {s};\n  b(): void;\n}}\n");
    for (before, after) in [
        ("s: string", "s?: string"),
        ("readonly s: string", "readonly s?: string"),
        ("s: string[] | number[]", "s?: string[] | number[]"),
    ] {
        let files = case(&split(before), &split(after), USES_K, K_USE);
        assert_broken(&files, K_MADE, "k.s.length");
    }
    for (statements, access) in [
        ("return k.s.trim()", "k.s.trim"),
        ("return (k.s).length", "(k.s).length"),
        ("use(k.a)\n  return k.s.length", "k.s.length"),
        ("const g = () => k.s.length\n  return g", "k.s.length"),
        ("if (o) {\n    return k.s.length\n  }", "k.s.length"),
        ("return k.s.length\n  if (!k.s) return 0", "k.s.length"),
    ] {
        assert_broken(&body(statements), K_MADE, access);
    }
    for added in [
        "export const u = (k: K) => k.s.length",
        "const k: K = { s: \"x\" }\nexport const n = k.s.length",
        "export class U {\n  u(k: K) { return k.s.length }\n}",
    ] {
        assert_broken(&prop(added), K_MADE, "k.s.length");
    }
}

#[test]
fn aliased_imports_and_uses_in_the_same_file_are_reported() {
    let user = "import { load as get } from \"./a\"\nexport const z = get\n";
    let files = case(LOAD, LOAD_AFTER, user, "export const n = get().length");
    assert_broken(&files, LOAD_MADE, "get().length");
    let user = "import type { K as L } from \"./a\"\nexport type Z = L\n";
    let files = case(K, K_AFTER, user, "export function u(k: L) { return k.s.length }");
    assert_broken(&files, K_MADE, "k.s.length");

    let pad = "\nfunction pad() {\n  one();\n  two();\n}\n\n";
    for (before, after, added, made, access) in [
        (LOAD, LOAD_AFTER, LOAD_USE, LOAD_MADE, "load().length"),
        (K, K_AFTER, K_USE, K_MADE, "k.s.length"),
    ] {
        let using = format!("{before}{pad}{added}\n");
        let own = file("a.ts", &format!("{before}{pad}"), &format!("{after}{pad}"), &using);
        assert_broken_in(&[own], &Repo::strict(), "a.ts", made, access);
    }
}

#[test]
fn configs_that_turn_on_null_checks_are_followed() {
    let checks = r#"{ "compilerOptions": { "strictNullChecks": true } }"#;
    let off = r#"{ "compilerOptions": { "strict": false } }"#;
    let cases: &[&[(&str, &str)]] = &[
        &[("tsconfig.json", checks)],
        &[(
            "tsconfig.json",
            "// strict\n{\n  \"compilerOptions\": {\n    /* all */ \"strict\": true,\n  },\n}\n",
        )],
        &[
            ("tsconfig.json", r#"{ "extends": "./configs/base" }"#),
            ("configs/base.json", STRICT),
        ],
        // Of several the later wins, and the file itself over all.
        &[
            ("tsconfig.json", r#"{ "extends": ["./off.json", "./on.json"] }"#),
            ("off.json", off),
            ("on.json", STRICT),
        ],
        &[
            (
                "tsconfig.json",
                r#"{ "extends": "./off.json", "compilerOptions": { "strict": true } }"#,
            ),
            ("off.json", off),
        ],
        // Nothing a base says matters then.
        &[(
            "tsconfig.json",
            r#"{ "extends": "@org/base", "compilerOptions": { "strictNullChecks": true } }"#,
        )],
        &[
            ("tsconfig.json", r#"{ "references": [{ "path": "./lib" }], "extends": "./on.json" }"#),
            ("on.json", STRICT),
        ],
    ];
    for files in cases {
        let repo = Repo::with(files);
        assert_broken_in(&load(LOAD_USE), &repo, "b.ts", LOAD_MADE, "load().length");
        assert_broken_in(&prop(K_USE), &repo, "b.ts", K_MADE, "k.s.length");
    }
}

#[test]
fn projects_without_certain_null_checks_are_silent() {
    let extends = r#"{ "extends": "./tsconfig.json", "compilerOptions": { "strict": true } }"#;
    let cases: &[&[(&str, &str)]] = &[
        &[],
        &[("other/tsconfig.json", STRICT)],
        &[("tsconfig.json", "{}")],
        &[("tsconfig.json", r#"{ "compilerOptions": { "strict": false } }"#)],
        &[(
            "tsconfig.json",
            r#"{ "compilerOptions": { "strict": true, "strictNullChecks": false } }"#,
        )],
        &[("tsconfig.json", r#"{ "compilerOptions": { "strict": true }"#)],
        &[("tsconfig.json", "strict")],
        // A base that can't be read may turn it off.
        &[(
            "tsconfig.json",
            r#"{ "extends": "@org/base", "compilerOptions": { "strict": true } }"#,
        )],
        &[
            (
                "tsconfig.json",
                r#"{ "extends": "./base.json", "compilerOptions": { "strict": true } }"#,
            ),
            ("base.json", r#"{ "compilerOptions": { "strictNullChecks": false } }"#),
        ],
        // It extends itself.
        &[("tsconfig.json", extends)],
    ];
    for files in cases {
        let repo = Repo::with(files);
        assert_silent_in(&load(LOAD_USE), &repo);
        assert_silent_in(&prop(K_USE), &repo);
    }
    // It exists but can't be read, or the files can't be listed.
    let mut unreadable = Repo::strict();
    unreadable.files[0].1 = None;
    let mut unlisted = Repo::strict();
    unlisted.no_names = true;
    for repo in [unreadable, unlisted] {
        assert_silent_in(&load(LOAD_USE), &repo);
        assert_silent_in(&prop(K_USE), &repo);
    }
}

#[test]
fn the_nearest_config_counts() {
    let in_app = |mut files: Vec<File>| {
        files[0].path = "app/src/a.ts";
        files[1].path = "app/src/b.ts";
        files
    };
    let off = r#"{ "compilerOptions": { "strict": false } }"#;
    let near = Repo::with(&[("tsconfig.json", off), ("app/tsconfig.json", STRICT)]);
    let far = Repo::with(&[("tsconfig.json", STRICT), ("app/tsconfig.json", off)]);
    let mut unreadable = Repo::with(&[("tsconfig.json", STRICT), ("app/tsconfig.json", "")]);
    unreadable.files[1].1 = None;
    for (files, made, access) in [
        (load(LOAD_USE), LOAD_MADE, "load().length"),
        (prop(K_USE), K_MADE, "k.s.length"),
    ] {
        let files = in_app(files);
        assert_broken_in(&files, &near, "app/src/b.ts", made, access);
        assert_silent_in(&files, &far);
        assert_silent_in(&files, &unreadable);
    }
}

#[test]
fn a_config_the_merge_changes_is_silent() {
    for changed in [STRICT, r#"{ "extends": "./base.json" }"#] {
        for mut files in [load(LOAD_USE), prop(K_USE)] {
            files.push(file("app/tsconfig.json", "", changed, ""));
            assert_silent(&files);
        }
    }
}

#[test]
fn the_merge_driver_is_silent() {
    // It has no repository, so it can't know whether null checks are on.
    for files in [load(LOAD_USE), prop(K_USE)] {
        for side in SIDES {
            assert_eq!(check(&files, side, None), []);
        }
    }
}

#[test]
fn optional_chains_assertions_and_writes_are_silent() {
    for added in [
        "export const n = load()?.length",
        "export const n = load()!.length",
        "export const n = (load())!.length",
        "export const n = (load() as string).length",
        "export const n = load?.().length",
        "export const n = load",
        "export const n = load()",
    ] {
        assert_silent(&load(added));
    }
    for statements in [
        "return k.s?.length",
        "return k.s!.length",
        "return (k.s)!.length",
        "return k?.s.length",
        "return k?.s?.length",
        "return (k.s as string).length",
        "k.s.length = 1",
        "k.s.length++",
        "delete k.s.length",
        "[k.s.length] = o",
        "return k.s",
        "return o.s.length",
    ] {
        assert_silent(&body(statements));
    }
}

#[test]
fn conditions_are_silent() {
    for (made, access) in [
        (load as fn(&str) -> Vec<File>, "load().length"),
        (body, "k.s.length"),
    ] {
        for statement in [
            "if (ACCESS) one()",
            "if (ACCESS > 1) one()",
            "while (ACCESS) one()",
            "do one(); while (ACCESS)",
            "for (; ACCESS; ) one()",
            "one(ACCESS ? 1 : 2)",
            "one(!ACCESS)",
            "one(o && ACCESS)",
            "one(o || ACCESS)",
            "one(o ?? ACCESS)",
            "switch (ACCESS) { case 1: one() }",
        ] {
            assert_silent(&made(&statement.replace("ACCESS", access)));
        }
    }
}

#[test]
fn uses_after_a_guard_are_silent() {
    for statements in [
        "if (!k.s) return\n  return k.s.length",
        "if (k.s) {\n    return k.s.length\n  }",
        "if (k.s === undefined) return\n  return k.s.length",
        "return k.s ? k.s.length : 0",
        "return k.s && k.s.length",
        "k.s = \"x\"\n  return k.s.length",
        "k.s ??= \"x\"\n  return k.s.length",
        "ok(k)\n  return k.s.length",
        "ok(k.s)\n  return k.s.length",
        "k[\"s\"] = \"x\"\n  return k.s.length",
        "const { s } = k\n  if (!s) return\n  return k.s.length",
    ] {
        assert_silent(&body(statements));
    }
    for added in [
        "if (load()) console.log(load().length)",
        "export const n = load() ? load().length : 0",
        "if (load() !== undefined) one()\nexport const n = load().length",
        "export const n = load() && load().length",
        "ok(load())\nexport const n = load().length",
    ] {
        assert_silent(&load(added));
    }
}

#[test]
fn unclear_functions_are_silent() {
    for (before, after) in [
        // The return type is not written out.
        (
            "export function load() { return \"x\" }\n",
            "export function load() { return undefined }\n",
        ),
        (
            "export function load() { return \"x\" }\n",
            "export function load(): string | undefined { return undefined }\n",
        ),
        (
            "export const load: () => string = () => \"x\"\n",
            "export const load: () => string | undefined = () => undefined\n",
        ),
        // The old type may be `any`, or have been nullable before.
        (
            "export function load(): any { return 1 }\n",
            "export function load(): any | undefined { return 1 }\n",
        ),
        (
            "export function load(): unknown { return 1 }\n",
            "export function load(): unknown | undefined { return 1 }\n",
        ),
        (
            "type T = any\nexport function load(): T { return 1 }\n",
            "type T = any\nexport function load(): T | undefined { return 1 }\n",
        ),
        (
            "import { T } from \"./t\"\nexport function load(): T { return 1 }\n",
            "import { T } from \"./t\"\nexport function load(): T | undefined { return 1 }\n",
        ),
        (
            "export function load(): string | null { return null }\n",
            "export function load(): string | null | undefined { return null }\n",
        ),
        // The type changed in another way too.
        (
            "export function load(): string { return \"x\" }\n",
            "export function load(): number[] | undefined { return [] }\n",
        ),
        // Generic, async, a generator, overloaded, or not a `const`.
        (
            "export function load<T>(): string { return \"x\" }\n",
            "export function load<T>(): string | undefined { return undefined }\n",
        ),
        (
            "export async function load(): string { return \"x\" }\n",
            "export async function load(): string | undefined { return undefined }\n",
        ),
        (
            "export function* load(): string { return \"x\" }\n",
            "export function* load(): string | undefined { return undefined }\n",
        ),
        (
            "export function load(): string;\nexport function load(): string { return \"x\" }\n",
            "export function load(): string;\nexport function load(): string | undefined { return \"x\" }\n",
        ),
        (
            "export let load = (): string => \"x\"\n",
            "export let load = (): string | undefined => undefined\n",
        ),
        // It is not exported by that name.
        (
            "export default function load(): string { return \"x\" }\n",
            "export default function load(): string | undefined { return undefined }\n",
        ),
    ] {
        assert_silent(&case(before, after, USES_LOAD, LOAD_USE));
    }
}

#[test]
fn unclear_properties_are_silent() {
    for (before, after) in [
        ("export interface K { s: any }\n", "export interface K { s?: any }\n"),
        (
            "export interface K { s: string | null }\n",
            "export interface K { s?: string | null }\n",
        ),
        ("export interface K { s: string }\n", "export interface K { s?: string[] }\n"),
        ("export interface K<T> { s: string }\n", "export interface K<T> { s?: string }\n"),
        (
            "export interface K extends B { s: string }\n",
            "export interface K extends B { s?: string }\n",
        ),
        (
            "export interface K { s: string; is(): this is L }\n",
            "export interface K { s?: string; is(): this is L }\n",
        ),
        ("export type K = { s: string }\n", "export type K = { s?: string }\n"),
        ("export class K { s: string }\n", "export class K { s?: string }\n"),
        (
            "export interface K { s: string }\nexport interface L extends K { s: string }\n",
            "export interface K { s?: string }\nexport interface L extends K { s: string }\n",
        ),
        ("export interface K { s(): string }\n", "export interface K { s?(): string }\n"),
    ] {
        assert_silent(&case(before, after, USES_K, K_USE));
    }
}

#[test]
fn unclear_names_and_receivers_are_silent() {
    for added in [
        "export function f(load: any) { return load().length }",
        "export function f() { const load = g; return load().length }",
        "export const f = (load) => load().length",
        "export function f() { return load`x`.length }",
    ] {
        assert_silent(&load(added));
    }
    for added in [
        // It was `undefined` before.
        "export function u(k?: K) { return k.s.length }",
        "export function u(k: K | L) { return k.s.length }",
        "export function u(k: K) { k = o; return k.s.length }",
        "export function u(k: K) { return o.map((k) => k.s.length) }",
        "export function u<K>(k: K) { return k.s.length }",
        "export function u() { var k: K = o; return k.s.length }",
        "export function u(k) { return k.s.length }",
        "export type N = (k: K) => typeof k.s.length",
    ] {
        assert_silent(&prop(added));
    }
    // From another module.
    let user = "import { load } from \"./other\"\nexport const z = load\n";
    assert_silent(&case(LOAD, LOAD_AFTER, user, LOAD_USE));
    let user = "import { K } from \"./other\"\nexport type Z = K\n";
    assert_silent(&case(K, K_AFTER, user, K_USE));
}

#[test]
fn an_unchanged_file_that_wins_over_the_index_is_silent() {
    let at_index = |mut files: Vec<File>| {
        files[0].path = "a/index.ts";
        files
    };
    let shadowed = Repo::with(&[("tsconfig.json", STRICT), ("a.ts", LOAD)]);
    for (files, made, access) in [
        (load(LOAD_USE), LOAD_MADE, "load().length"),
        (prop(K_USE), K_MADE, "k.s.length"),
    ] {
        let files = at_index(files);
        assert_broken(&files, made, access);
        assert_silent_in(&files, &shadowed);
    }
}

#[test]
fn suppressed_errors_and_other_declarations_are_silent() {
    for comment in ["// @ts-ignore", "// @ts-expect-error", "// @ts-nocheck"] {
        assert_silent(&load(&format!("{comment}\n{LOAD_USE}")));
        assert_silent(&prop(&format!("{comment}\n{K_USE}")));
    }
    for (files, more) in [
        (
            load(LOAD_USE),
            "declare module \"./a\" { export function load(): any }\n",
        ),
        (prop(K_USE), "declare module \"./a\" { interface K { t: 1 } }\n"),
    ] {
        let mut files = files;
        files.push(file("c.ts", "", "", more));
        assert_silent(&files);
    }
    // A file that can't be read may extend the interface.
    let mut files = prop(K_USE);
    files.push(file("c.vue", "", "", "interface L extends K {}\n"));
    assert_silent(&files);
}

#[test]
fn what_was_broken_or_there_before_is_silent() {
    for (before, after, user, added) in [
        (LOAD, LOAD_AFTER, USES_LOAD, LOAD_USE),
        (K, K_AFTER, USES_K, K_USE),
    ] {
        let with = format!("{user}{added}\n");
        // Both changes on one side, or on both.
        let both = [
            file("a.ts", before, after, before),
            file("b.ts", user, &with, user),
        ];
        assert_silent(&both);
        let twice = [
            file("a.ts", before, after, before),
            file("b.ts", user, &with, &with),
        ];
        assert_silent(&twice);
        // The use is in the base already, and only something else is new.
        let old = [
            file("a.ts", before, after, before),
            file("b.ts", &with, &with, &format!("{with}export const q = 1\n")),
        ];
        assert_silent(&old);
        // The type was nullable in the base, or both sides made it so.
        let nullable = [
            file("a.ts", after, &format!("{after}// more\n"), after),
            file("b.ts", user, user, &with),
        ];
        assert_silent(&nullable);
        let agreed = [
            file("a.ts", before, after, after),
            file("b.ts", user, user, &with),
        ];
        assert_silent(&agreed);
        // The changing side has such a use elsewhere.
        let mut broken = case(before, after, user, added);
        broken.push(file("c.ts", "", &with, ""));
        assert_silent(&broken);
    }
    // One in a condition is broken as well.
    let mut broken = load(LOAD_USE);
    let text = "import { load } from \"./a\"\nif (load().length) one()\n";
    broken.push(file("c.ts", text, text, text));
    broken[2].making.push_str("two()\n");
    assert_silent(&broken);
    // Annotating the receiver of an old use doesn't make it new.
    let old = format!("{USES_K}export function u(k) {{ return k.s.length }}\n");
    let typed = format!("{USES_K}export function u(k: K) {{ return k.s.length }}\n");
    assert_silent(&[
        file("a.ts", K, K_AFTER, K),
        file("b.ts", &old, &old, &typed),
    ]);
}

#[test]
fn the_repository_is_not_asked_without_something_to_report() {
    for files in [load("export const n = 1"), prop("export const n = 1")] {
        let repo = Repo::strict();
        assert_silent_in(&files, &repo);
        assert_eq!(repo.asked.get(), 0);
    }
}
