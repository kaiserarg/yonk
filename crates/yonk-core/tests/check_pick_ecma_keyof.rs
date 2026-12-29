//! A `const key: keyof K = 'a'` one side adds after the other side renamed or
//! removed the property `a` of `K`: git merges it clean and it no longer
//! compiles (bead yonk-1lp83.345).
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that changes the type, and
/// that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const K: &str = "export interface K { a: number; b: number }\n";
const K2: &str = "export interface K { a2: number; b: number }\n";
const U0: &str = "import { K } from \"./a\"\nexport type Z = K\n";
const U: &str = "import { K } from \"./a\"\nexport type Z = K\nexport const key: keyof K = 'a'\n";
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
/// and the use written `ty`.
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

/// The use in [`U`], as a message shows it.
const KEY: &str = "key: keyof K = 'a'";

#[test]
fn bead_case() {
    let k = "export interface K {\n  a: number;\n  b: string;\n}\n";
    let k2 = "export interface K {\n  a2: number;\n  b: string;\n}\n";
    let u0 = "import { K } from './a';\n\nexport type Z = K;\n";
    let u = "import { K } from './a';\n\nexport type Z = K;\n\nexport const key: keyof K = 'a';\n";
    assert_found("bead", &[("a.ts", [k, k2, k]), ("b.ts", [u0, u0, u])], "b.ts", KEY);
}

#[test]
fn reported_for_each_kind_of_type() {
    #[rustfmt::skip]
    let table = [
        ("renamed on one line", K, K2),
        ("removed on one line", K, "export interface K { b: number }\n"),
        ("removed", "export interface K {\n  a: number;\n  b: number;\n}\n",
            "export interface K {\n  b: number;\n}\n"),
        ("last one removed", "export interface K {\n  a: number;\n}\n", "export interface K {}\n"),
        ("object type", "export type K = { a: number; b: number }\n",
            "export type K = { a2: number; b: number }\n"),
        ("object type, one per line", "export type K = {\n  a: number;\n  b: number;\n};\n",
            "export type K = {\n  b: number;\n};\n"),
    ];
    for (name, before, after) in table {
        let files = [("a.ts", [before, after, before]), ("b.ts", [U0, U0, U])];
        assert_found(name, &files, "b.ts", KEY);
    }
}

#[test]
fn reported_for_each_kind_of_use() {
    #[rustfmt::skip]
    let table = [
        ("let", "import { K } from './a'\nexport let key: keyof K = 'a'\n", KEY),
        ("var", "import { K } from './a'\nexport var key: keyof K = 'a'\n", KEY),
        ("double quotes", "import { K } from './a'\nexport const key: keyof K = \"a\"\n", "key: keyof K = \"a\""),
        ("not exported", "import { K } from './a'\nconst key: keyof K = 'a'\n", KEY),
        ("in a function", "import { K } from './a'\nexport function f() {\n  const key: keyof K = 'a'\n  return key\n}\n", KEY),
        ("second declarator", "import { K } from './a'\nexport const n = 1, key: keyof K = 'a'\n", KEY),
        ("wrapped", "import { K } from './a'\nexport const key: keyof K =\n  'a'\n", KEY),
        ("type import", "import type { K } from './a'\nexport const key: keyof K = 'a'\n", KEY),
        ("alias", "import { K as J } from './a'\nexport const key: keyof J = 'a'\n", "key: keyof J = 'a'"),
        ("namespace import", "import * as ns from './a'\nexport const key: keyof ns.K = 'a'\n", "key: keyof ns.K = 'a'"),
        ("own Pick", "import { K } from './a'\ntype Pick<A, B> = [A, B]\ntype P = Pick<K, 'a'>\nconst key: keyof K = 'a'\n", KEY),
        ("with a Pick", "import { K } from './a'\nconst key: keyof K = 'a'\ntype P = Pick<K, 'a'>\n", KEY),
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
        format!("{K}{PAD}const key: keyof K = 'a'\n"),
    ];
    let file = ("x.ts", versions.each_ref().map(String::as_str));
    assert_found("one file", &[file], "x.ts", KEY);
}

#[test]
fn types_with_unknown_properties() {
    #[rustfmt::skip]
    let table = [
        ("index signature", "export interface K { [k: string]: number; a: number }\n",
            "export interface K { [k: string]: number; a2: number }\n"),
        ("index signature added", K, "export interface K { [k: string]: number }\n"),
        ("extends", "import { J } from 'j'\nexport interface K extends J { a: number }\n",
            "import { J } from 'j'\nexport interface K extends J { b: number }\n"),
        ("moved to a base", K,
            "interface J { a: number }\nexport interface K extends J { b: number }\n"),
        ("generic", "export interface K<T = 1> { a: T }\n", "export interface K<T = 1> { b: T }\n"),
    ];
    for (name, before, after) in table {
        assert_silent(name, &[("a.ts", [before, after, before]), added(U)]);
    }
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
fn another_type_or_value() {
    for code in [
        // A wider or other type.
        "const key: keyof K | string = 'a'",
        "const key: string | keyof K = 'a'",
        "const key: (keyof K)[] = ['a']",
        "const key: keyof K[] = 'length'",
        "const key: keyof K['b'] = 'toFixed'",
        "const k = { a: 1 }\nconst key: keyof typeof k = 'a'\ntype Z = K",
        "const key: string = 'a'\ntype Z = keyof K",
        // Another value.
        "const key: keyof K = 'a' as keyof K",
        "const key = 'a' as keyof K",
        "const key: keyof K = 'a' satisfies string",
        "const key: keyof K = ('a')",
        "const key: keyof K = `a`",
        "const key: keyof K = '\\x61'",
        "let key: keyof K",
        "const a = 'b'\nconst key: keyof K = a",
    ] {
        let text = with(code);
        assert_silent(code, &[A, added(&text)]);
        assert_silent(code, &[A, ("b.tsx", ["", "", &text])]);
    }
    let cast = with("const key: keyof K = <any>'a'");
    assert_silent("angle bracket cast", &[A, added(&cast)]);
}

#[test]
fn already_broken() {
    let more = format!("{U}{PAD}");
    let gone = "export interface K { b: number }\n";
    let files = [("a.ts", [K2, gone, K2]), ("b.ts", [U, U, &more])];
    assert_silent("base", &files);
    assert_silent("the changing side left it", &[A, ("b.ts", [U, U, &more])]);
    let never = U.replace("'a'", "'z'");
    assert_silent("a key that never was", &[A, added(&never)]);
}

#[test]
fn one_side_only() {
    assert_silent("both by one side", &[A, ("b.ts", [U0, U, U0])]);
    assert_silent("type only", &[A, ("b.ts", [U0; 3])]);
    assert_silent("use only", &[("a.ts", [K; 3]), ("b.ts", [U0, U0, U])]);
}

#[test]
fn still_valid() {
    assert_silent("other key", &[A, added(&U.replace("'a'", "'b'"))]);
    let optional = "export interface K { a?: number; b: number }\n";
    assert_silent("optional", &[("a.ts", [K, optional, K]), added(U)]);
}

#[test]
fn doubt_about_the_use() {
    #[rustfmt::skip]
    let table = [
        ("ts-ignore", "import { K } from './a'\n// @ts-ignore\nconst key: keyof K = 'a'\n"),
        ("ts-nocheck", "// @ts-nocheck\nimport { K } from './a'\nconst key: keyof K = 'a'\n"),
        ("declare", "import { K } from './a'\ndeclare const key: keyof K\n"),
        ("in a namespace", "import { K } from './a'\nnamespace N {\n  export const key: keyof K = 'a'\n}\n"),
        ("shadowed", "import { K } from './a'\nfunction f<K extends { a: 1 }>() {\n  const key: keyof K = 'a'\n}\n"),
        ("package", "import { K } from 'a'\nconst key: keyof K = 'a'\n"),
    ];
    for (name, text) in table {
        assert_silent(name, &[A, added(text)]);
    }
    assert_silent("d.ts", &[A, ("b.d.ts", ["", "", U])]);
}

#[test]
fn a_file_outside_the_merge_wins_over_an_index() {
    let files = [("a/index.ts", [K, K2, K]), ("b.ts", [U0, U0, U])];
    for side in SIDES {
        let found = findings("shadowed", &files, side, Some(&Repo(&[("a.ts", K)])));
        assert_eq!(found, []);
        let found = findings("index", &files, side, Some(&Repo(&[])));
        assert_eq!(found, [want("b.ts", "a", KEY, side)]);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "export interface K { a: number }\nconst k: keyof K = 'a';\n",
        "export interface K { b: 1 }\nconst k: keyof = 'a'\n",
        "export interface K {}\nconst k: keyof K = '",
        "export interface K { 'é': 1 }\nconst k: keyof K. = 'é'\n",
        "export interface K { 'é': 1 }\nconst k: keyof K = 'é'\n",
        "export type K = { '': 1 };\nconst : keyof K = ''\n",
        "export type K =\nlet k: keyof keyof K = 'a', : keyof\n",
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
