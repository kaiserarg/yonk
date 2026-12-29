//! A `Pick<K, "a">` one side adds after the other side renamed or removed the
//! property `a` of `K`: git merges it clean and it no longer compiles (bead
//! yonk-1lp83.212).
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that changes the type, and
/// that of the side that adds the `Pick`.
type File<'a> = (&'a str, [&'a str; 3]);

const K: &str = "export interface K { a: number; b: number }\n";
const K2: &str = "export interface K { a2: number; b: number }\n";
const U0: &str = "import { K } from \"./a\"\nexport type Z = K\n";
const U: &str = "import { K } from \"./a\"\nexport type Z = K\nexport type P = Pick<K, \"a\">\n";
const A: File = ("a.ts", [K, K2, K]);
const PAD: &str = "\nexport function pad() {\n  one();\n  two();\n}\n\n";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The files outside the merge.
struct Repo<'a>(&'a [(&'a str, &'a str)]);

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Git's clean merge of `files`, checked with the type changed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, changed, used])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*changed, *used),
                MergeSide::Theirs => (*used, *changed),
            };
            let merged = merge_lines(base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "{name}: conflicts\n{}", merged.text);
            (*path, [*base, ours, theirs], merged.text)
        })
        .collect();
    let versions: Vec<FileVersions> = merged
        .iter()
        .map(|(path, [base, ours, theirs], merged)| FileVersions {
            path,
            base,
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

/// Every version parses: without this a silent case could pass by accident.
fn assert_parses(name: &str, files: &[File]) {
    for (path, versions) in files {
        let lang = Language::from_path(std::path::Path::new(path)).unwrap();
        for text in versions {
            assert!(parse_entities(lang, text).is_ok(), "{name}\n{text}");
        }
    }
}

fn want(path: &str, key: &str, ty: &str, side: MergeSide) -> Finding {
    let (label, other) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: key.to_string(),
        side: Some(side),
        message: format!(
            "{label} renamed or removed the property `{key}` of `K`, but {other} added a `{ty}`"
        ),
    }
}

/// Exactly one finding in both side orders, in `path`, for the property `a`
/// and the type written `ty`.
fn assert_found(name: &str, files: &[File], path: &str, ty: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let found = findings(name, files, side, None);
        assert_eq!(found, [want(path, "a", ty, side)], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        let mut found = findings(name, files, side, None);
        found.retain(|f| f.kind == FindingKind::BrokenReference);
        assert_eq!(found, [], "{name}");
    }
}

/// `b.ts` with `text` added by the other side.
fn added(text: &str) -> File<'_> {
    ("b.ts", ["", "", text])
}

/// `b.ts` that imports `K` and has `code`, all added.
fn with(code: &str) -> String {
    format!("import {{ K }} from \"./a\"\n{code}\n")
}

#[test]
fn bead_case() {
    // The bead's files, without a newline at the end.
    let texts = [K, K2, U0, U].map(str::trim_end);
    let [k, k2, u0, u] = texts;
    let files = [("a.ts", [k, k2, k]), ("b.ts", [u0, u0, u])];
    assert_found("bead", &files, "b.ts", "Pick<K, \"a\">");
}

#[test]
fn reported_for_each_kind_of_type() {
    #[rustfmt::skip]
    let table = [
        ("one per line", "export interface K {\n  a: number\n  b: number\n}\n",
            "export interface K {\n  a2: number\n  b: number\n}\n"),
        ("removed", "export interface K {\n  a: number;\n  b: number;\n}\n",
            "export interface K {\n  b: number;\n}\n"),
        ("last one removed", "export interface K {\n  a: number;\n}\n", "export interface K {}\n"),
        ("joined to one line", "export interface K {\n  a: number;\n  b: number;\n}\n",
            "export interface K { b: number }\n"),
        ("removed on one line", K, "export interface K { b: number }\n"),
        ("object type", "export type K = { a: number; b: number }\n",
            "export type K = { a2: number; b: number }\n"),
        ("object type, one per line", "export type K = {\n  a: number;\n  b: number;\n};\n",
            "export type K = {\n  b: number;\n};\n"),
        ("interface to object type", K, "export type K = { b: number }\n"),
        ("method", "export interface K {\n  a(): void;\n  a(n: number): void;\n  b: number;\n}\n",
            "export interface K {\n  b: number;\n}\n"),
        ("quoted", "export interface K { \"a\": number; b: number }\n",
            "export interface K { 'x-2': number; b: number }\n"),
        ("optional", "export interface K { a?: number; readonly b: number }\n",
            "export interface K { readonly b: number }\n"),
        ("call signature", "export interface K {\n  (): void;\n  new (): K;\n  // The a.\n  a: number;\n}\n",
            "export interface K {\n  (): void;\n  new (): K;\n}\n"),
    ];
    for (name, before, after) in table {
        let files = [("a.ts", [before, after, before]), ("b.ts", [U0, U0, U])];
        assert_found(name, &files, "b.ts", "Pick<K, \"a\">");
    }
}

#[test]
fn reported_for_each_kind_of_use() {
    #[rustfmt::skip]
    let table = [
        ("single quotes", "import { K } from './a'\nexport type P = Pick<K, 'a'>\n", "Pick<K, 'a'>"),
        ("two keys", "import { K } from './a'\nexport type P = Pick<K, 'a' | 'b'>\n", "Pick<K, 'a' | 'b'>"),
        ("three keys", "import { K } from './a'\nexport type P = Pick<K, | 'b' | 'a' | 'b'>\n",
            "Pick<K, | 'b' | 'a' | 'b'>"),
        ("wrapped", "import { K } from './a'\nexport type P = Pick<\n  K,\n  'a'\n>\n", "Pick< K, 'a' >"),
        ("type import", "import type { K } from './a'\nexport type P = Pick<K, 'a'>\n", "Pick<K, 'a'>"),
        ("alias", "import { K as J } from './a.js'\nexport type P = Pick<J, 'a'>\n", "Pick<J, 'a'>"),
        ("namespace import", "import * as ns from './a'\nexport type P = Pick<ns.K, 'a'>\n", "Pick<ns.K, 'a'>"),
        ("parameter", "import { K } from './a'\nexport function f(k: Pick<K, 'a'>) {\n  return k\n}\n",
            "Pick<K, 'a'>"),
        ("in another type", "import { K } from './a'\nexport type P = Partial<Pick<K, 'a'>>[]\n", "Pick<K, 'a'>"),
        ("extends", "import { K } from './a'\nexport interface P extends Pick<K, 'a'> {}\n", "Pick<K, 'a'>"),
        ("in a class", "import { K } from './a'\nexport class C {\n  k?: Pick<K, 'a'>;\n}\n", "Pick<K, 'a'>"),
        ("twice", "import { K } from './a'\nexport type P = Pick<K, 'a'>\nexport type Q = Pick<K, 'a' | 'b'>\n",
            "Pick<K, 'a'>"),
        ("beside one it can't read",
            "import { K } from './a'\nexport type P = Pick<K, 'a'>\nexport type Q = Pick<K, keyof K>\n",
            "Pick<K, 'a'>"),
    ];
    for (name, text, ty) in table {
        assert_found(name, &[A, added(text)], "b.ts", ty);
        assert_found(name, &[A, ("b.tsx", ["", "", text])], "b.tsx", ty);
    }
}

#[test]
fn reported_in_one_file() {
    let versions = [
        format!("{K}{PAD}"),
        format!("{K2}{PAD}"),
        format!("{K}{PAD}type P = Pick<K, \"a\">\n"),
    ];
    let file = ("x.ts", versions.each_ref().map(String::as_str));
    assert_found("one file", &[file], "x.ts", "Pick<K, \"a\">");
    // Not exported, but the file is a module.
    let private = versions.each_ref().map(|t| t.replace("export interface", "interface"));
    let file = ("x.ts", private.each_ref().map(String::as_str));
    assert_found("private", &[file], "x.ts", "Pick<K, \"a\">");
}

#[test]
fn two_keys_are_two_findings() {
    let gone = "export interface K { c: number }\n";
    let used = with("export type P = Pick<K, \"a\" | \"b\">");
    for side in SIDES {
        let files = [("a.ts", [K, gone, K]), added(&used)];
        let ty = "Pick<K, \"a\" | \"b\">";
        let want = [want("b.ts", "a", ty, side), want("b.ts", "b", ty, side)];
        assert_eq!(findings("two", &files, side, None), want);
    }
}

#[test]
fn omit_takes_any_key() {
    let used = with("export type P = Omit<K, \"a\">\nexport type Q = Pick<K, \"b\">");
    assert_silent("Omit", &[A, added(&used)]);
}

#[test]
fn types_with_unknown_properties() {
    #[rustfmt::skip]
    let table = [
        ("index signature", "{ [k: string]: number; a: number }", "{ [k: string]: number; a2: number }"),
        ("index signature added", "{ a: number }", "{ [k: string]: number }"),
        ("computed", "{ a: number; [s]: number }", "{ [s]: number }"),
        ("number", "{ a: number; 1: number }", "{ 1: number }"),
        ("escaped", "{ a: number; b: number }", "{ '\\x61': number; b: number }"),
    ];
    for (name, before, after) in table {
        for head in ["export interface K", "export type K ="] {
            let [before, after] = [before, after].map(|body| format!("{head} {body}\n"));
            assert_silent(name, &[("a.ts", [&before, &after, &before]), added(U)]);
        }
    }
    #[rustfmt::skip]
    let table = [
        ("mapped", "export type K = { a: number }\n", "export type K = { [k in 'a']: number }\n"),
        ("intersection", "export type K = { a: number }\n", "export type K = { b: number } & J\n"),
        ("generic", "export interface K<T = 1> { a: T }\n", "export interface K<T = 1> { b: T }\n"),
        ("class", "export class K {\n  a = 1;\n  b = 2;\n}\n", "export class K {\n  b = 2;\n}\n"),
    ];
    for (name, before, after) in table {
        assert_silent(name, &[("a.ts", [before, after, before]), added(U)]);
    }
}

#[test]
fn a_type_that_extends() {
    let before = "import { J } from 'j'\nexport interface K extends J { a: number }\n";
    let after = "import { J } from 'j'\nexport interface K extends J { b: number }\n";
    assert_silent("extends", &[("a.ts", [before, after, before]), added(U)]);
    // The property moved to a base.
    let after = "interface J { a: number }\nexport interface K extends J { b: number }\n";
    assert_silent("moved to a base", &[("a.ts", [K, after, K]), added(U)]);
}

#[test]
fn merged_declarations() {
    let twin = "export interface K { c: number }\n";
    let versions = [K, K2, K].map(|k| format!("{k}{PAD}{twin}"));
    let file = ("a.ts", versions.each_ref().map(String::as_str));
    assert_silent("same file", &[file, added(U)]);
    let augment = "import './a'\ndeclare module './a' {\n  interface K { a: number }\n}\n";
    assert_silent("declare module", &[A, ("d.ts", [augment; 3]), added(U)]);
}

#[test]
fn keys_that_are_no_strings() {
    for ty in [
        "type P = Pick<K, keyof K>",
        "type P<T extends keyof K> = Pick<K, T>",
        "type P = Pick<K, `a`>",
        "type P<T extends keyof K> = Pick<K, \"a\" | T>",
        "type P = Pick<K, (\"a\")>",
        "type P = Pick<K, Exclude<\"a\", \"a\">>",
        "type P = Pick<K, \"\\x61\">",
    ] {
        assert_silent(ty, &[A, added(&with(ty))]);
    }
}

#[test]
fn doubt_about_the_use() {
    #[rustfmt::skip]
    let table = [
        ("own Pick", "import { K } from './a'\ntype Pick<A, B> = [A, B]\ntype P = Pick<K, 'a'>\n"),
        ("imported Pick", "import { K } from './a'\nimport { Pick } from 'p'\ntype P = Pick<K, 'a'>\n"),
        ("another Pick", "import { K } from './a'\nimport * as p from 'p'\ntype P = p.Pick<K, 'a'>\n"),
        ("shadowed", "import { K } from './a'\nfunction f<K extends { a: 1 }>(k: Pick<K, 'a'>) {}\n"),
        ("own K", "export interface K { a: number }\ntype P = Pick<K, 'a'>\n"),
        ("package", "import { K } from 'a'\ntype P = Pick<K, 'a'>\n"),
        ("path alias", "import { K } from '@/a'\ntype P = Pick<K, 'a'>\n"),
        ("default import", "import K from './a'\ntype P = Pick<K, 'a'>\n"),
        ("not imported", "export {}\ntype P = Pick<K, 'a'>\n"),
        ("other type", "import { K, J } from './a'\ntype P = Pick<J, 'a'>\n"),
        ("nested namespace", "import * as ns from './a'\ntype P = Pick<ns.m.K, 'a'>\n"),
        ("another type around K", "import { K } from './a'\ntype P = Pick<Partial<K>, 'a'>\n"),
        ("ts-ignore", "import { K } from './a'\n// @ts-ignore\ntype P = Pick<K, 'a'>\n"),
        ("ts-ignore on one line",
            "import { K } from './a'\n// @ts-ignore\nclass C { k?: Pick<K, 'a'> }\n"),
        ("ts-expect-error",
            "import { K } from './a'\nclass C {\n  // @ts-expect-error later\n  k?: Pick<K, 'a'>;\n}\n"),
        ("ts-nocheck", "// @ts-nocheck\nimport { K } from './a'\ntype P = Pick<K, 'a'>\n"),
        ("conditional", "import { K } from './a'\ntype P<T> = T extends K ? Pick<K, 'a'> : never\n"),
        ("in a namespace", "import { K } from './a'\nnamespace N {\n  export type P = Pick<K, 'a'>\n}\n"),
        ("declare", "import { K } from './a'\ndeclare function f(k: Pick<K, 'a'>): void\n"),
        ("comment", "import { K } from './a'\n// Pick<K, 'a'>\ntype P = K\n"),
    ];
    for (name, text) in table {
        assert_silent(name, &[A, added(text)]);
    }
    assert_silent("d.ts", &[A, ("b.d.ts", ["", "", U])]);
}

#[test]
fn doubt_about_the_type() {
    let private = [K, K2, K].map(|k| k.replace("export ", ""));
    let [base, changed, _] = private.each_ref().map(String::as_str);
    assert_silent("script", &[("a.ts", [base, changed, base]), added(U)]);
    let used = format!("{base}{PAD}type P = Pick<K, \"a\">\n").replace("export ", "");
    let versions = [base, changed].map(|k| format!("{k}{PAD}").replace("export ", ""));
    let file = ("a.ts", [versions[0].as_str(), &versions[1], &used]);
    assert_silent("used in a script", &[file]);
    let listed = private.each_ref().map(|k| format!("{k}export {{ K }}\n"));
    let file = ("a.ts", listed.each_ref().map(String::as_str));
    assert_silent("exported by a list", &[file, added(U)]);
    let default = [K, K2, K].map(|k| k.replace("export ", "export default "));
    let file = ("a.ts", default.each_ref().map(String::as_str));
    assert_silent("default export", &[file, added(U)]);

    let barrel = U.replace("./a", "./c");
    let file = ("c.ts", ["export { K } from './a'\n"; 3]);
    assert_silent("barrel", &[A, file, added(&barrel)]);
    assert_silent("two files of that path", &[A, ("a/index.ts", [K; 3]), added(U)]);
}

#[test]
fn one_side_only() {
    assert_silent("both by one side", &[A, ("b.ts", [U0, U, U0])]);
    assert_silent("type only", &[A, ("b.ts", [U0; 3])]);
    assert_silent("use only", &[("a.ts", [K; 3]), ("b.ts", [U0, U0, U])]);
}

#[test]
fn already_broken() {
    let more = format!("{U}{PAD}");
    assert_silent("base", &[("a.ts", [K2, "export interface K { b: number }\n", K2]), ("b.ts", [U, U, &more])]);
    assert_silent("the changing side left it", &[A, ("b.ts", [U, U, &more])]);
    assert_silent("a key that never was", &[A, added(&U.replace("\"a\"", "\"z\""))]);
    let mixed = with("export type P = Pick<K, \"a\" | \"z\">");
    assert_silent("one key that never was", &[A, added(&mixed)]);
}

#[test]
fn still_valid() {
    for (name, after) in [
        ("optional", "export interface K { a?: number; b: number }\n"),
        ("another type", "export interface K { a: string; b: number }\n"),
        ("reordered", "export interface K { b: number; a: number }\n"),
        ("other one removed", "export interface K { a: number }\n"),
        ("now a method", "export interface K {\n  a(): number\n}\n"),
    ] {
        assert_silent(name, &[("a.ts", [K, after, K]), added(U)]);
    }
    assert_silent("other key", &[A, added(&U.replace("\"a\"", "\"b\""))]);
    // The changing side renamed its old use too.
    let old = format!("{U}{PAD}");
    let renamed = old.replace("\"a\"", "\"a2\"");
    let edited = format!("{old}export type Q = K\n");
    assert_silent("both updated", &[A, ("b.ts", [&old, &renamed, &edited])]);
}

#[test]
fn a_file_outside_the_merge_wins_over_an_index() {
    let files = [("a/index.ts", [K, K2, K]), ("b.ts", [U0, U0, U])];
    for side in SIDES {
        let found = findings("shadowed", &files, side, Some(&Repo(&[("a.ts", K)])));
        assert_eq!(found, []);
        let found = findings("index", &files, side, Some(&Repo(&[])));
        assert_eq!(found, [want("b.ts", "a", "Pick<K, \"a\">", side)]);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "export interface K { a: number }\ntype P = Pick<K, 'a'>;\n",
        "export interface K {}\ntype P = Pick<>;\n",
        "export interface K { b: 1 }\ntype P = Pick<K>;\ntype Q = Pick<K, 'a', 'b'>;\n",
        "export type K = { '': 1 };\ntype P = Pick<K, ''>;\n",
        "export interface K { a: number\ntype P = Pick<K, 'a'\n",
        "export interface K {\n  'é': 1;\n  ü(): void;\n}\ntype P = Pick<K, 'é' | 'ü'>;\n",
        "export interface É { é: 1 }\ntype P = Pick<É, 'é'>;\n",
        "export type K =\ntype P = Pick<K., '>;\n",
    ];
    for base in texts {
        for ours in texts {
            for theirs in texts {
                check(Language::TypeScript, base, ours, theirs, ours);
                check(Language::Tsx, base, ours, theirs, theirs);
            }
        }
    }
}
