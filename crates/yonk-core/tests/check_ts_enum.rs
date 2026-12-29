//! Bead yonk-zdx9t: one side removes a member of a TypeScript enum, the other
//! adds a use of it. Both texts merge cleanly and the result no longer
//! type-checks. Only `E.B` and `E['B']` use a member, never a bare `B`
//! outside the enum. Every case runs with the removal on either side.

use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::Language;

/// `[base, removing side, using side, merged]` of one file.
type Versions = [String; 4];

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// A file whose enum `before` one side turns into `after`, while the other
/// side appends `added`.
fn file(before: &str, after: &str, added: &str) -> Versions {
    let text =
        |e: &str, tail: &str| format!("{e}\nexport function a() {{\n  return 1;\n}}\n{tail}");
    let tail = format!("\n{added}\n");
    [
        text(before, ""),
        text(after, ""),
        text(before, &tail),
        text(after, &tail),
    ]
}

/// A file only the using side changes.
fn user(before: &str, after: &str) -> Versions {
    [before, before, after, after].map(str::to_string)
}

fn broken(findings: Vec<Finding>) -> Vec<(Option<String>, String, Option<MergeSide>)> {
    findings
        .into_iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .map(|f| (f.path, f.symbol, f.side))
        .collect()
}

/// `check` on one file, with `side` the removing one.
fn one(lang: Language, v: &Versions, side: MergeSide) -> Vec<(String, Option<MergeSide>)> {
    let [base, x, y, merged] = v;
    let (ours, theirs) = match side {
        MergeSide::Ours => (x, y),
        MergeSide::Theirs => (y, x),
    };
    broken(check(lang, base, ours, theirs, merged))
        .into_iter()
        .map(|(_, symbol, side)| (symbol, side))
        .collect()
}

/// `check_merge` over several files, with `side` the removing one.
fn many(
    files: &[(&str, Versions)],
    side: MergeSide,
) -> Vec<(Option<String>, String, Option<MergeSide>)> {
    let files: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, x, y, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (x, y),
                MergeSide::Theirs => (y, x),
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
    broken(check_merge(&files))
}

const AB: &str = "export enum E {\n  A,\n  B,\n}\n";
const A: &str = "export enum E {\n  A,\n}\n";
const AB_SET: &str = "export enum E {\n  A = 1,\n  B = 2,\n}\n";
const A_SET: &str = "export enum E {\n  A = 1,\n}\n";
const USE: &str = "export function h() {\n  return E.B;\n}";

#[test]
fn a_use_of_a_removed_member_is_reported() {
    let ts = Language::TypeScript;
    let own = "export enum E {\n  A,\n  B,\n  C = B | 4,\n}\n";
    let own_merged = "export enum E {\n  A,\n  C = B | 4,\n}\n";
    let mut cases = vec![
        ("implicit", ts, file(AB, A, USE)),
        ("tsx", Language::Tsx, file(AB, A, USE)),
        ("explicit", ts, file(AB_SET, A_SET, USE)),
        ("subscript", ts, file(AB, A, "export const h = E['B'];")),
        ("non-null", ts, file(AB, A, "export const h = E!.B;")),
        ("parentheses", ts, file(AB, A, "export const h = (E).B;")),
        ("type", ts, file(AB, A, "export let h: E.B;")),
        ("typeof", ts, file(AB, A, "export let h: typeof E.B;")),
        (
            "one line",
            ts,
            file("enum E { A, B }\n", "enum E { A }\n", USE),
        ),
        (
            "string name",
            ts,
            file("enum E {\n  A,\n  'B',\n}\n", "enum E {\n  A,\n}\n", USE),
        ),
        (
            "local namespace",
            ts,
            file(
                "namespace N {\n  export enum E {\n    A = 1,\n    B = 2,\n  }\n}\n",
                "namespace N {\n  export enum E {\n    A = 1,\n  }\n}\n",
                "export const h = N.E.B;",
            ),
        ),
        (
            "own initializer",
            ts,
            [AB, A, own, own_merged].map(str::to_string),
        ),
    ];
    for prefix in ["const enum", "declare enum", "export declare const enum"] {
        let as_prefix = |e: &str| e.replace("export enum", prefix);
        cases.push((prefix, ts, file(&as_prefix(AB), &as_prefix(A), USE)));
    }
    for (name, lang, v) in &cases {
        for side in SIDES {
            assert_eq!(
                one(*lang, v, side),
                [("B".to_string(), Some(side))],
                "{name}, removed by {side:?}"
            );
        }
    }
}

#[test]
fn a_use_in_another_file_is_reported_there() {
    let cases = [
        ("src/use.ts", "import { E } from './e';", "E.B"),
        ("src/use.ts", "import { E as F } from './e';", "F.B"),
        ("src/use.ts", "import * as m from './e';", "m.E.B"),
        (
            "src/use.ts",
            "import type * as m from './e';",
            "0 as any; export let t: m.E.B",
        ),
        ("src/use.ts", "import E from './e';", "E['B']"),
        ("src/use.js", "import { E } from './e';", "E.B"),
    ];
    for (before, after) in [(AB, A), (AB_SET, A_SET)] {
        for (path, import, expr) in cases {
            let base = format!("{import}\nexport const a = 1;\n");
            let uses = format!("{base}\nexport const h = {expr};\n");
            let files = [
                (
                    "src/e.ts",
                    [before, after, before, after].map(str::to_string),
                ),
                (path, user(&base, &uses)),
            ];
            for side in SIDES {
                assert_eq!(
                    many(&files, side),
                    [(Some(path.to_string()), "B".to_string(), Some(side))],
                    "{import} {expr}, removed by {side:?}"
                );
            }
        }
    }
}

/// The parser makes the members of an enum with explicit values entities, so
/// a use counts there unless it is known to be of something else.
#[test]
fn an_unresolved_use_of_an_explicit_member_is_reported() {
    let ts = Language::TypeScript;
    let object = "export const E = { A: 1 } as const;\n";
    let frozen = "export const E = Object.freeze({ A: 1, C: { B: 1 } });\n";
    let class = "export class E {\n  static A = 1;\n}\n";
    let cases = [
        ("became an object without it", file(AB_SET, object, USE)),
        ("became a frozen object", file(AB_SET, frozen, USE)),
        ("became a class", file(AB_SET, class, USE)),
        ("non-null", file(AB_SET, A_SET, "export const h = E!.B;")),
        (
            "parentheses",
            file(AB_SET, A_SET, "export const h = (E).B;"),
        ),
        (
            "alias",
            file(AB_SET, A_SET, "import X = E;\nexport const h = X.B;"),
        ),
        (
            "variable",
            file(AB_SET, A_SET, "const X = E;\nexport const h = X.B;"),
        ),
        (
            "destructured",
            file(AB_SET, A_SET, "export const { B: h } = E;"),
        ),
        (
            "parameter of the enum's type",
            file(AB_SET, A_SET, "export const h = (e: typeof E) => e.B;"),
        ),
        (
            "a parameter of that name elsewhere",
            file(
                AB_SET,
                A_SET,
                "import X = E;\nexport const g = (X: any) => X.B;\nexport const h = X.B;",
            ),
        ),
    ];
    for (name, v) in &cases {
        for side in SIDES {
            assert_eq!(
                one(ts, v, side),
                [("B".to_string(), Some(side))],
                "{name}, removed by {side:?}"
            );
        }
    }

    let barrel = "export { E as K } from './e';\n";
    let object_file = [AB_SET, object, AB_SET, object].map(str::to_string);
    let enum_file = [AB_SET, A_SET, AB_SET, A_SET].map(str::to_string);
    let across = [
        ("const { E } = require('./e');", "E.B"),
        ("const { E } = await import('./e');", "E.B"),
        ("const m = require('./e');", "m.E.B"),
        ("import m = require('./e');", "m.E.B"),
        ("import K from './e';", "K.B"),
        ("import { K } from './barrel';", "K.B"),
        ("import { E } from './e';", "E.B"),
    ];
    for e in [&enum_file, &object_file] {
        for (import, expr) in across {
            let base = format!("{import}\nexport const a = 1;\n");
            let uses = format!("{base}\nexport const h = {expr};\n");
            let files = [
                ("src/e.ts", e.clone()),
                ("src/barrel.ts", user(barrel, barrel)),
                ("src/use.ts", user(&base, &uses)),
            ];
            for side in SIDES {
                assert_eq!(
                    many(&files, side),
                    [(Some("src/use.ts".to_string()), "B".to_string(), Some(side))],
                    "{import} {expr}, removed by {side:?}"
                );
            }
        }
    }
}

#[test]
fn other_uses_and_edits_are_not_reported() {
    let with = |e: &str, rest: &str| format!("{e}{rest}");
    let f_enum = "export enum F {\n  B,\n}\n";
    let bare = "export function h(B: number) {\n  return B;\n}";
    let local = "export function h() {\n  const B = 1;\n  return { B, x: B };\n}";
    let cases = [
        (
            "another enum has it",
            file(&with(AB, f_enum), &with(A, f_enum), "export const h = F.B;"),
        ),
        (
            "another enum has it, explicit",
            file(
                &with(AB_SET, f_enum),
                &with(A_SET, f_enum),
                "import G = F;\nexport const h = F.B;",
            ),
        ),
        (
            "another object has it, explicit",
            file(AB_SET, A_SET, "const o = { B: 1 };\nexport const h = o.B;"),
        ),
        (
            "reordered",
            file(AB, "export enum E {\n  B,\n  A,\n}\n", USE),
        ),
        ("bare parameter", file(AB, A, bare)),
        ("bare parameter, explicit", file(AB_SET, A_SET, bare)),
        ("bare local", file(AB, A, local)),
        ("bare local, explicit", file(AB_SET, A_SET, local)),
        (
            "member of another object",
            file(AB, A, "export const h = (o: any) => o.B + o.E.B;"),
        ),
        (
            "member of another object, explicit",
            file(AB_SET, A_SET, "export const h = (o: any) => o.B;"),
        ),
        (
            "became an object",
            file(AB, "export const E = { A: 0, B: 1 } as const;\n", USE),
        ),
        (
            "became an object, explicit",
            file(AB_SET, "export const E = { A: 1, B: 2 } as const;\n", USE),
        ),
        (
            "a member without a value joins",
            file(
                AB_SET,
                "export enum E {\n  A = 1,\n  B = 2,\n  C,\n}\n",
                USE,
            ),
        ),
        (
            "a merged namespace exports it",
            file(
                AB,
                &with(A, "export namespace E {\n  export const B = 1;\n}\n"),
                USE,
            ),
        ),
        ("removed by both", [AB, A, A, A].map(str::to_string)),
        (
            "in a comment or string",
            file(AB, A, "// E.B\nexport const h = 'E.B';"),
        ),
    ];
    for (name, v) in &cases {
        for side in SIDES {
            assert_eq!(
                one(Language::TypeScript, v, side),
                [],
                "{name}, changed by {side:?}"
            );
        }
    }
}

#[test]
fn other_files_are_not_reported() {
    let import = "import { E } from './e';\nexport const a = 1;\n";
    let renamed = "import { X as E } from './x';\nexport const a = 1;\n";
    let used = |base: &str| format!("{base}\nexport const h = E.B;\n");
    let moved = [
        ("src/e.ts", [AB, "", AB, ""].map(str::to_string)),
        ("src/new.ts", ["", AB, "", AB].map(str::to_string)),
        ("src/use.ts", user(import, &used(import))),
    ];
    let other = [
        ("src/e.ts", [AB, A, AB, A].map(str::to_string)),
        ("src/use.ts", user(renamed, &used(renamed))),
    ];
    // `F` keeps its `B`; the use names it through an alias.
    let f_enum = "export enum F {\n  B,\n}\n";
    let alias = "import { F as G } from './f';\nexport const a = 1;\n";
    let aliased = [
        (
            "src/e.ts",
            [AB_SET, A_SET, AB_SET, A_SET].map(str::to_string),
        ),
        ("src/f.ts", user(f_enum, f_enum)),
        (
            "src/use.ts",
            user(alias, &format!("{alias}\nexport const h = G.B;\n")),
        ),
    ];
    // Only the enum's own file says it became an object that has `B`.
    let object = "export const E = { A: 1, B: 2 } as const;\n";
    let became = [
        (
            "src/e.ts",
            [AB_SET, object, AB_SET, object].map(str::to_string),
        ),
        ("src/use.ts", user(import, &used(import))),
    ];
    for side in SIDES {
        assert_eq!(many(&aliased, side), [], "alias of F, {side:?}");
        assert_eq!(many(&became, side), [], "an object, {side:?}");
        assert_eq!(many(&moved, side), [], "moved by {side:?}");
        assert_eq!(many(&other, side), [], "another E, {side:?}");
    }
}

/// An unfinished merge is reported by its markers; the check must only not
/// panic or guess from the broken enum.
#[test]
fn conflict_markers_are_not_judged() {
    let merged = "export enum E {\n  A,\n<<<<<<< ours\n=======\n  B,\n  C,\n>>>>>>> theirs\n}\n\
                  export const h = E.B;\n";
    let theirs = "export enum E {\n  A,\n  B,\n  C,\n}\nexport const h = E.B;\n";
    for side in SIDES {
        let v = [AB, A, theirs, merged].map(str::to_string);
        assert_eq!(one(Language::TypeScript, &v, side), [], "{side:?}");
    }
}
