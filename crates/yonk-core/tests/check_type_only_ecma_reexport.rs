//! Bead yonk-r4tix: the uses of `check_type_only_ecma_declaration.rs` through a
//! namespace import or a re-export. Every case runs with the typed side on
//! either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const ENUM: &str = "export enum E { A = 'a', B = 'b' }\n";
const UNION: &str = "export type E = 'a' | 'b';\n";
const CLASS: &str = "export class K { n = 1; }\n";
const IFACE: &str = "export interface K { n: number }\n";
const U: &str = "export const u = 0;\n";
const STAR: &str = "import * as a from './a';\n";
const VIA_E: &str = "import { E } from './b';\n";
const RE_E: &str = "export { E } from './a';\n";
const RE_K: &str = "export { K } from './a';\n";

/// The three inputs of a merge of one file.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    /// The side that turns the declaration into a type.
    typed: String,
    /// The side that adds the use.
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

/// A file that no side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// What [`check_merge`] finds in the clean line merge, with `side` the typed
/// one. `valid`: every version must parse without an error.
fn check(files: &[File], side: MergeSide, valid: bool) -> Vec<Finding> {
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
                let ok = parse_entities(lang, text).is_ok();
                assert!(ok || !valid, "does not parse:\n{text}");
            }
            (f, ours, theirs, merged.text)
        })
        .collect();
    let versions: Vec<_> = merged
        .iter()
        .map(|(f, ours, theirs, merged)| FileVersions {
            path: f.path,
            base: &f.base,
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

/// Exactly one finding, for `symbol` in `path`: the typed side `turned` it, and
/// the other `added` a use.
#[track_caller]
fn assert_reported_in(files: &[File], path: &str, symbol: &str, turned: &str, added: &str) {
    for (side, other) in [(SIDES[0], SIDES[1]), (SIDES[1], SIDES[0])] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!(
                "{} turned {turned}, but {} added {added}",
                name(side),
                name(other)
            ),
        };
        let using: Vec<_> = files.iter().map(|f| &f.using).collect();
        assert_eq!(check(files, side, true), [want], "{using:#?}");
    }
}

#[track_caller]
fn assert_silent(files: &[File]) {
    for side in SIDES {
        let found = check(files, side, true);
        let using: Vec<_> = files.iter().map(|f| (&f.typed, &f.using)).collect();
        assert!(found.is_empty(), "{found:#?}\n{using:#?}");
    }
}

/// `a.ts` goes from `value` to `typed`, and the other side makes `u.ts` `using`.
fn star(value: &str, typed: &str, added: &str) -> Vec<File> {
    let using = format!("{STAR}\n{added}\n");
    vec![
        file("a.ts", value, typed, value),
        file("u.ts", U, U, &using),
    ]
}

fn star_enum(added: &str) -> Vec<File> {
    star(ENUM, UNION, added)
}

/// `b.ts` is `barrel`, and the other side makes `u.ts` import `E` from it.
fn via(barrel: &str, added: &str) -> Vec<File> {
    let using = format!("{VIA_E}\n{added}\n");
    vec![
        file("a.ts", ENUM, UNION, ENUM),
        same("b.ts", barrel),
        file("u.ts", U, U, &using),
    ]
}

/// `u.ts` goes from `old` to `using` on the other side.
fn case_u(old: &str, using: &str) -> Vec<File> {
    vec![
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", old, old, using),
    ]
}

#[track_caller]
fn assert_enum(files: &[File], added: &str) {
    assert_reported_in(files, "u.ts", "E", "the enum `E` into a type", added);
}

#[test]
fn a_use_through_a_namespace_import_is_reported() {
    assert_enum(&star_enum("export const u = a.E.A;"), "`a.E.A` (line 3)");
    let class = star(CLASS, IFACE, "export const u = new a.K();");
    let turned = "the class `K` into an interface";
    assert_reported_in(&class, "u.ts", "K", turned, "`new a.K()` (line 3)");
    let typed = "export let e: a.E;\nexport let t: typeof a.E;\nexport const u = a.E.A;";
    assert_enum(&star_enum(typed), "`a.E.A` (line 5)");
    // `<a>` is an HTML element, not the namespace.
    let mut jsx = star_enum("export const u = <a href=\"x\">{a.E.A}</a>;");
    jsx[1].path = "u.tsx";
    let added = "`a.E.A` (line 3)";
    assert_reported_in(&jsx, "u.tsx", "E", "the enum `E` into a type", added);
}

#[test]
fn a_use_through_a_re_export_is_reported() {
    assert_enum(&via(RE_E, "export const u = E.A;"), "`E.A` (line 3)");
    let mut class = via(RE_K, "export const u = new K();");
    class[0] = file("a.ts", CLASS, IFACE, CLASS);
    class[2].using = "import { K } from './b';\n\nexport const u = new K();\n".into();
    let turned = "the class `K` into an interface";
    assert_reported_in(&class, "u.ts", "K", turned, "`new K()` (line 3)");
    // The using side adds the re-export itself.
    let mut new = via(RE_E, "export const u = E.A;");
    new[1] = file("b.ts", "", "", RE_E);
    assert_enum(&new, "`E.A` (line 3)");
    let beside = "export { E } from './a.js';\nexport * from './c';\n";
    assert_enum(&via(beside, "export const u = E.A;"), "`E.A` (line 3)");
}

#[test]
fn an_unclear_namespace_name_is_silent() {
    for added in [
        "export const f = (a: any) => a.E.A;",
        "export function f() {\n  const a = pick();\n  return a.E.A;\n}",
        "export const u = a.E.A;\nexport const f = ({ a }: any) => 1;",
        "export const u = a.E.A;\ng(a);",
        "export const u = a.E.A;\nconst { E } = a;",
        "export const u = a.E.A;\nexport const all = { a };",
        "export const u = a['E'].A;",
        "// @ts-ignore\nexport const u = a.E.A;",
    ] {
        assert_silent(&star_enum(added));
    }
}

#[test]
fn a_type_use_or_another_member_is_silent() {
    for added in [
        "export let e: a.E;",
        "export let t: typeof a.E;",
        "export const u = a.F.A;",
        "export const u = other.E.A;",
    ] {
        assert_silent(&star_enum(added));
    }
    assert_silent(&via(RE_E, "export let e: E;"));
    let mut files = star_enum("export const u = a.E.A;");
    files[1].using = "import type * as a from './a';\n\nexport const u = a.E.A;\n".into();
    assert_silent(&files);
}

#[test]
fn a_re_export_that_is_not_plainly_the_name_is_silent() {
    for barrel in [
        "export { E } from './c';\n",
        "export * from './a';\n",
        "export { X as E } from './a';\n",
        "export { E as F } from './a';\n",
        "export type { E } from './a';\n",
        "export { type E } from './a';\n",
        "export { E } from './a';\nconst E = 1;\n",
        "export { E } from './c';\nexport { E } from './a';\n",
        "import { E } from './a';\nexport { E };\n",
    ] {
        assert_silent(&via(barrel, "export const u = E.A;"));
    }
    // One side points the re-export elsewhere.
    for typed_side in [true, false] {
        let mut files = via(RE_E, "export const u = E.A;");
        let other = "export { E } from './c';\n";
        let barrel = &mut files[1];
        let changed = if typed_side {
            &mut barrel.typed
        } else {
            &mut barrel.using
        };
        *changed = other.to_string();
        assert_silent(&files);
    }
}

#[test]
fn two_files_that_could_provide_the_name_are_silent() {
    let good = via(RE_E, "export const u = E.A;");
    for twin in ["b/index.ts", "b.tsx", "a/index.ts", "a.tsx"] {
        let mut files = good.clone();
        files.push(same(twin, "export const other = 1;\n"));
        assert_silent(&files);
    }
    let mut star = star_enum("export const u = a.E.A;");
    star.push(same("a/index.ts", ENUM));
    assert_silent(&star);
    // Two steps.
    let mut two = via("export { E } from './c';\n", "export const u = E.A;");
    two.push(same("c.ts", RE_E));
    assert_silent(&two);
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    for (import, used) in [(STAR, "a.E"), (VIA_E, "E")] {
        let old = format!("{import}\nexport const v = {used}.B;\n");
        let more = format!("{old}\nexport const u = {used}.A;\n");
        let using = format!("{import}\nexport const u = {used}.A;\n");
        let a = file("a.ts", ENUM, UNION, ENUM);
        let b = same("b.ts", RE_E);
        // The typed side has a use of its own, in the same file or another.
        assert_silent(&[a.clone(), b.clone(), file("u.ts", &old, &old, &more)]);
        let w = file("w.ts", &using, &using, U);
        assert_silent(&[a.clone(), b.clone(), file("u.ts", U, U, &using), w]);
        // One side makes both changes.
        assert_silent(&[a, b, file("u.ts", U, &using, U)]);
    }
}

#[test]
fn an_unclear_namespace_elsewhere_keeps_a_named_finding() {
    let using = "import { E } from './a';\n\nexport const u = E.A;\n";
    let mut files = case_u(U, using);
    let w = "import * as a from './a';\n\nf(a);\nexport let e: a.E;\n";
    files.push(same("w.ts", w));
    assert_enum(&files, "`E.A` (line 3)");
}

#[test]
fn an_unclear_namespace_beside_it_keeps_a_named_finding() {
    let old = "import { E } from './a';\nimport * as a from './a';\n\nf(a);\n";
    let using = format!("{old}\nexport const u = E.A;\n");
    assert_enum(&case_u(old, &using), "`E.A` (line 6)");
}

#[test]
fn a_use_through_a_namespace_that_is_passed_on_is_already_broken() {
    let using = "import { E } from './a';\n\nexport const u = E.A;\n";
    for passed in [
        "f(a);",
        "const { F } = a;",
        "export const all = { a };",
        "a['F'];",
    ] {
        let mut files = case_u(U, using);
        let w = format!("import * as a from './a';\n\n{passed}\nexport const v = a.E.B;\n");
        files.push(same("w.ts", &w));
        assert_silent(&files);
    }
}
