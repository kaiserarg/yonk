//! Bead yonk-1lp83.303: one side turns an exported TypeScript enum or class
//! into a type or an interface, the other adds a use of it as a value in a file
//! that imports it. Git merges both cleanly and the result does not compile.
//! Every case runs with the retyping side on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const ENUM: &str = "export enum E { A = 'a', B = 'b' }\n";
const UNION: &str = "export type E = 'a' | 'b';\n";
const CLASS: &str = "export class K { n = 1; }\n";
const IFACE: &str = "export interface K { n: number }\n";
const USER: &str = "export const u = 0;\n";
const IMPORT_E: &str = "import { E } from './a';\n";
const IMPORT_K: &str = "import { K } from './a';\n";

/// Keeps two hunks of one file apart.
const PADS: &str = "
export const mid = 1;
export const mid2 = 2;
export const mid3 = 3;

";

/// One file: its path, the base, the side that retypes, the side that uses.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    typed: String,
    using: String,
}

fn file(path: &'static str, base: &str, typed: &str, using: &str) -> File {
    File {
        path,
        base: base.to_string(),
        typed: typed.to_string(),
        using: using.to_string(),
    }
}

/// `a.ts` goes from `value` to `typed`, and `u.ts` from [`USER`] to `using`.
fn case(value: &str, typed: &str, using: &str) -> Vec<File> {
    vec![
        file("a.ts", value, typed, value),
        file("u.ts", USER, USER, using),
    ]
}

/// [`case`] for the enum `E` and an importer with `code` in it.
fn enum_case(code: &str) -> Vec<File> {
    case(ENUM, UNION, &format!("{IMPORT_E}{code}\n"))
}

/// [`case`] for the class `K` and an importer with `code` in it.
fn class_case(code: &str) -> Vec<File> {
    case(CLASS, IFACE, &format!("{IMPORT_K}{code}\n"))
}

/// What [`check_merge`] finds in the clean line merge of `files`, with `side`
/// the one that retypes. `parse`: every version must parse.
#[track_caller]
fn findings(files: &[File], side: MergeSide, parse: bool) -> Vec<Finding> {
    let merged: Vec<_> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.typed, &f.using),
                MergeSide::Theirs => (&f.using, &f.typed),
            };
            let merged = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "conflicts:\n{}", merged.text);
            let lang = Language::from_path(Path::new(f.path)).unwrap();
            for text in [&f.base, ours, theirs, &merged.text] {
                assert!(
                    !parse || parse_entities(lang, text).is_ok(),
                    "does not parse:\n{text}"
                );
            }
            (f.path, &f.base, ours, theirs, merged.text)
        })
        .collect();
    let versions: Vec<_> = merged
        .iter()
        .map(|(path, base, ours, theirs, merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

fn name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    }
}

/// Exactly one finding, in the last file, for the local name `symbol` of the
/// export `export` of the first file.
#[track_caller]
fn assert_reported_as(files: &[File], export: &str, symbol: &str, added: &str, line: usize) {
    let (home, user) = (files[0].path, files[files.len() - 1].path);
    for (side, other) in [(SIDES[0], SIDES[1]), (SIDES[1], SIDES[0])] {
        let want = Finding {
            path: Some(user.to_string()),
            // `yonk check` exits 2 for every kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!(
                "{} turned `{export}` of `{home}` into a type, but {} added {added} \
                 (line {line} of `{user}`)",
                name(side),
                name(other)
            ),
        };
        assert_eq!(findings(files, side, true), [want], "{}", files[1].using);
    }
}

#[track_caller]
fn assert_reported(files: &[File], symbol: &str, added: &str, line: usize) {
    assert_reported_as(files, symbol, symbol, added, line);
}

#[track_caller]
fn assert_silent(files: &[File]) {
    for side in SIDES {
        let found = findings(files, side, true);
        let texts: Vec<_> = files.iter().map(|f| (&f.typed, &f.using)).collect();
        assert!(found.is_empty(), "{found:#?}\n{texts:#?}");
    }
}

#[test]
fn enum_became_a_union() {
    let files = enum_case("\nexport const u = E.A;");
    assert_reported(&files, "E", "`E.A`", 3);
}

#[test]
fn class_became_an_interface() {
    let files = class_case("\nexport const u = new K();");
    assert_reported(&files, "K", "`new K()`", 3);
}

#[test]
fn every_form_of_declaration_is_read() {
    let class_type = "export type K = { n: number };\n";
    let rows = [
        ("export const enum E { A = 'a' }\n", UNION, "E", "E.A"),
        ("export abstract class K { n = 1; }\n", IFACE, "K", "f(K)"),
        (CLASS, class_type, "K", "new K()"),
        (ENUM, "export interface E { a: 1 }\n", "E", "E.A"),
        (
            "enum E { A = 'a' }\nexport { E };\n",
            "type E = 'a';\nexport { E };\n",
            "E",
            "E.A",
        ),
        (
            "enum E { A = 'a' }\nexport { E };\n",
            "type E = 'a';\nexport type { E };\n",
            "E",
            "E.A",
        ),
        // Two interfaces merge into one type.
        (
            CLASS,
            "export interface K { n: number }\nexport interface K { m: number }\n",
            "K",
            "new K()",
        ),
    ];
    for (value, typed, symbol, code) in rows {
        let using = format!("import {{ {symbol} }} from './a';\n{code};\n");
        let files = case(value, typed, &using);
        assert_reported(&files, symbol, &format!("`{code}`"), 2);
    }
    let files = case(
        "export abstract class K { n = 1; }\n",
        IFACE,
        &format!("{IMPORT_K}class C extends K {{}}\n"),
    );
    assert_reported(&files, "K", "`extends K`", 2);
}

/// The parser makes such members entities, so the merge also loses `A`, which
/// another check may report beside the enum.
#[test]
fn an_enum_with_implicit_members_is_reported() {
    let files = case(
        "export enum E { A, B }\n",
        "export type E = 0 | 1;\n",
        &format!("{IMPORT_E}export const u = E.A;\n"),
    );
    for side in SIDES {
        let found = findings(&files, side, true);
        let ours: Vec<_> = found.iter().filter(|f| f.symbol == "E").collect();
        assert_eq!(ours.len(), 1, "{found:#?}");
        assert_eq!(ours[0].side, Some(side));
        assert!(ours[0].message.contains("into a type"), "{found:#?}");
    }
}

#[test]
fn an_import_under_another_name_or_path_is_read() {
    let files = case(
        ENUM,
        UNION,
        "import { E as F } from './a';\nexport const u = F.A;\n",
    );
    assert_reported_as(&files, "E", "F", "`F.A`", 2);

    let rows = [
        ("a.ts", "u.ts", "./a.js"),
        ("a.ts", "u.ts", "./a.ts"),
        ("a.tsx", "u.tsx", "./a"),
        ("a.tsx", "u.tsx", "./a.js"),
        ("a.tsx", "u.tsx", "./a.jsx"),
        ("lib/a.ts", "app/u.ts", "../lib/a"),
        ("lib/index.ts", "app/u.ts", "../lib/index"),
    ];
    for (home, user, source) in rows {
        let using = format!("import {{ E }} from '{source}';\nexport const u = E.A;\n");
        let files = [
            file(home, ENUM, UNION, ENUM),
            file(user, USER, USER, &using),
        ];
        assert_reported(&files, "E", "`E.A`", 2);
    }
}

#[test]
fn a_user_that_imports_the_name_already_or_is_new_is_read() {
    let old = format!("{IMPORT_K}export let k: K;\n");
    let files = [
        file("a.ts", CLASS, IFACE, CLASS),
        file("u.ts", &old, &old, &format!("{old}k = new K();\n")),
    ];
    assert_reported(&files, "K", "`new K()`", 3);

    let files = [
        file("a.ts", CLASS, IFACE, CLASS),
        file("u.ts", "", "", &format!("{IMPORT_K}new K();\n")),
    ];
    assert_reported(&files, "K", "`new K()`", 2);
}

#[test]
fn a_type_position_is_no_value_use() {
    for code in [
        "export let e: E;",
        "export let e: typeof E;",
        "export let e: typeof E.A;",
        "export let e = 'a' as E;",
    ] {
        assert_silent(&enum_case(code));
        // Not because of something else in it: a real use is still seen.
        assert_reported(&enum_case(&format!("{code}\nf(E);")), "E", "`f(E)`", 3);
    }
    let code = "export class C implements K { n = 1; }";
    assert_silent(&class_case(code));
    let files = class_case(&format!("{code}\nnew K();"));
    assert_reported(&files, "K", "`new K()`", 3);
}

#[test]
fn a_name_that_is_still_a_value_is_left_alone() {
    let using = format!("{IMPORT_E}export const u = E.A;\n");
    for value in [
        "export const E = { A: 'a', B: 'b' } as const;\n",
        "export namespace E { export const A = 'a'; }\n",
        "export function E() {}\n",
        "const { E } = all;\nexport { E };\n",
        "const x = { A: 'a' };\nexport { x as E };\n",
        "import { E } from './b';\n",
        // It may export a value `E`.
        "export * from './b';\n",
    ] {
        assert_silent(&case(ENUM, &format!("{UNION}{value}"), &using));
    }
    assert_silent(&case(
        ENUM,
        "type E = 'a' | 'b';\nconst E = { A: 'a' } as const;\nexport { E };\n",
        &using,
    ));
    // An interface beside the class adds to it.
    let using = format!("{IMPORT_K}new K();\n");
    assert_silent(&case(CLASS, &format!("{CLASS}{IFACE}"), &using));
}

#[test]
fn a_shadowed_name_is_left_alone() {
    for code in [
        "export function g(E: any) {\n  return E.A;\n}",
        "export function g() {\n  const E = pick();\n  return E.A;\n}",
        "export function g({ E }: any) {\n  return E.A;\n}",
        "try {\n  f();\n} catch (E) {\n  f(E.A);\n}",
        "export const g = (E: any) => E.A;",
    ] {
        assert_silent(&enum_case(code));
    }
}

#[test]
fn an_import_that_may_lead_elsewhere_is_left_alone() {
    let user = |source: &str| {
        let using = format!("import {{ E }} from '{source}';\nexport const u = E.A;\n");
        file("u.ts", USER, USER, &using)
    };
    let home = |path| file(path, ENUM, UNION, ENUM);
    // `./a` may be either file.
    let twin = |path| file(path, "f(1);\n", "f(1);\n", "f(2);\n");
    assert_silent(&[home("a.ts"), twin("a.tsx"), user("./a")]);
    assert_silent(&[home("a.ts"), twin("a.js"), user("./a")]);
    assert_silent(&[home("a.ts"), twin("a/index.ts"), user("./a")]);
    for (path, source) in [
        // An unchanged `a.ts` would win.
        ("a/index.ts", "./a"),
        ("index/index.ts", "./index"),
        ("index.ts", "."),
        ("a.ts", "./b"),
        ("a.ts", "a"),
        ("a.ts", "@/a"),
        ("a.ts", "./a.tsx"),
        ("a.tsx", "./a.ts"),
        ("a.mts", "./a.mjs"),
        ("a.d.ts", "./a"),
    ] {
        assert_silent(&[home(path), user(source)]);
    }
    // A second import of the name, and a type-only one.
    for imports in [
        "import { E } from './a';\nimport { E as F } from './a';\n",
        "import type { E } from './a';\n",
    ] {
        assert_silent(&case(ENUM, UNION, &format!("{imports}f(E.A);\n")));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_not_reported() {
    let used = format!("{IMPORT_E}export const u = E.A;\n");
    let padded = |text: &str| format!("{text}{PADS}");
    let more = |text: &str| format!("{text}{PADS}f(E.B);\n");
    // The retyping side has a use of its own.
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", &padded(&used), &padded(&used), &more(&used)),
    ]);
    // One side makes both changes, the other none.
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", USER, &used, USER),
    ]);
    assert_silent(&[
        file("a.ts", ENUM, ENUM, UNION),
        file("u.ts", USER, USER, &used),
    ]);
    // The base is broken already.
    assert_silent(&[
        file("a.ts", UNION, &format!("{UNION}f();\n"), UNION),
        file("u.ts", &padded(&used), &padded(&used), &more(&used)),
    ]);
    // Both sides turn it into a type.
    assert_silent(&[
        file("a.ts", ENUM, UNION, UNION),
        file("u.ts", USER, USER, &used),
    ]);
    // The use is as old as the base, and only moved.
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", &used, USER, &used),
    ]);
}

#[test]
fn a_file_that_can_not_be_judged_is_left_alone() {
    for off in ["@ts-ignore", "@ts-expect-error"] {
        assert_silent(&enum_case(&format!("// {off}\nf(E.A);")));
    }
    let using = format!("{IMPORT_E}export const u = E.A;\n");
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.d.ts", USER, USER, &using),
    ]);

    let broken = "function (((\n";
    let bad = |text: &str| format!("{text}{broken}");
    for files in [
        [
            file("a.ts", &bad(ENUM), &bad(UNION), &bad(ENUM)),
            file("u.ts", USER, USER, &using),
        ],
        [
            file("a.ts", ENUM, UNION, ENUM),
            file("u.ts", USER, USER, &bad(&using)),
        ],
    ] {
        for side in SIDES {
            let found = findings(&files, side, false);
            assert!(found.is_empty(), "{found:#?}");
        }
    }
}

#[test]
fn a_type_only_import_is_reported_once() {
    let old = format!("{IMPORT_K}{PADS}");
    let files = [
        file("a.ts", CLASS, IFACE, CLASS),
        file(
            "u.ts",
            &old,
            &old.replace("import {", "import type {"),
            &format!("{old}new K();\n"),
        ),
    ];
    for (side, other) in [(SIDES[0], SIDES[1]), (SIDES[1], SIDES[0])] {
        let found = findings(&files, side, true);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(
            found[0].message,
            format!(
                "{} made the import of `K` type-only, but {} added `new K()`",
                name(side),
                name(other)
            )
        );
    }
}
