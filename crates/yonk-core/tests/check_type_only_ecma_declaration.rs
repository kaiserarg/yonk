//! Bead yonk-1lp83.303: one side turns an exported TypeScript enum or class
//! into a type or an interface, the other adds a use of it as a value in a file
//! that imports it. Git merges both cleanly and the result does not compile.
//! Every case runs with the typed side on either side.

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
const IMPORT_E: &str = "import { E } from './a';\n";
const IMPORT_K: &str = "import { K } from './a';\n";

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

/// `a.ts` goes from `value` to `typed`, and the other side makes `u.ts` `using`.
fn case(value: &str, typed: &str, using: &str) -> Vec<File> {
    vec![
        file("a.ts", value, typed, value),
        file("u.ts", U, U, using),
    ]
}

/// [`case`] for the enum, with `added` below its import.
fn uses_enum(added: &str) -> Vec<File> {
    case(ENUM, UNION, &format!("{IMPORT_E}\n{added}\n"))
}

/// [`case`] for the class, with `added` below its import.
fn uses_class(added: &str) -> Vec<File> {
    case(CLASS, IFACE, &format!("{IMPORT_K}\n{added}\n"))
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
fn assert_enum(files: &[File], added: &str) {
    assert_reported_in(files, "u.ts", "E", "the enum `E` into a type", added);
}

#[track_caller]
fn assert_class(files: &[File], added: &str) {
    assert_reported_in(files, "u.ts", "K", "the class `K` into an interface", added);
}

#[track_caller]
fn assert_silent(files: &[File]) {
    for side in SIDES {
        let found = check(files, side, true);
        let using: Vec<_> = files.iter().map(|f| (&f.typed, &f.using)).collect();
        assert!(found.is_empty(), "{found:#?}\n{using:#?}");
    }
}

#[test]
fn enum_became_a_union() {
    assert_enum(&uses_enum("export const u = E.A;"), "`E.A` (line 3)");
}

#[test]
fn class_became_an_interface() {
    assert_class(&uses_class("export const u = new K();"), "`new K()` (line 3)");
}

#[test]
fn every_form_of_declaration_and_use_is_reported() {
    for (added, quoted) in [
        ("export const f = (x: any) => x instanceof K;", "`x instanceof K` (line 3)"),
        ("export class L extends K {}", "`extends K` (line 3)"),
        ("export const f = [\n  1,\n  K,\n];", "a value use of `K` (line 5)"),
        ("export let k: K;\n\nexport const u = new K();", "`new K()` (line 5)"),
    ] {
        assert_class(&uses_class(added), quoted);
    }
    let renamed = "import { E as F } from './a';\n\nexport const u = F.A;\n";
    assert_enum(&case(ENUM, UNION, renamed), "`F.A` (line 3)");
    let script = "import { E } from './a.js';\n\nexport const u = E.A;\n";
    assert_enum(&case(ENUM, UNION, script), "`E.A` (line 3)");

    let new_k = format!("{IMPORT_K}\nexport const u = new K();\n");
    let class = "export abstract class K { n = 1; }\n";
    assert_class(&case(class, IFACE, &new_k), "`new K()` (line 3)");
    let using = format!("{IMPORT_E}\nexport const u = E.A;\n");
    let const_enum = "export const enum E { A = 'a', B = 'b' }\n";
    assert_enum(&case(const_enum, UNION, &using), "`E.A` (line 3)");
    // A file that only the using side has.
    let new_file = vec![file("a.ts", ENUM, UNION, ENUM), file("u.ts", "", "", &using)];
    assert_enum(&new_file, "`E.A` (line 3)");
}

#[test]
fn a_file_that_already_uses_the_type_is_reported() {
    let old = format!("{IMPORT_E}\nexport let e: E;\n");
    let using = format!("{old}\nexport const u = E.A;\n");
    let files = [
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", &old, &old, &using),
    ];
    assert_enum(&files, "`E.A` (line 5)");
}

#[test]
fn a_lost_member_is_reported_once() {
    // The members of these are entities, so the broken-reference check may
    // report the member itself.
    let long = "export enum E {\n  A = 'a',\n  B = 'b',\n}\n";
    let make = "export class K {\n  static make() {\n    return 1;\n  }\n}\n";
    let e = format!("{IMPORT_E}\nexport const u = E.A;\n");
    let k = format!("{IMPORT_K}\nexport const u = K.make();\n");
    for files in [case(long, UNION, &e), case(make, IFACE, &k)] {
        for side in SIDES {
            let found = check(&files, side, true);
            assert_eq!(found.len(), 1, "{found:#?}");
            assert_eq!(found[0].path.as_deref(), Some("u.ts"));
            assert_eq!(found[0].side, Some(side));
        }
    }
}

#[test]
fn a_use_as_a_type_is_silent() {
    for added in [
        "export let e: E;",
        "export const f = (e: E): E => e;",
        "export let t: typeof E;",
        "export type T = Record<E, number>;",
    ] {
        assert_silent(&uses_enum(added));
        // A real use beside it is still seen.
        let line = added.lines().count() + 3;
        let both = uses_enum(&format!("{added}\nexport const u = E.A;"));
        assert_enum(&both, &format!("`E.A` (line {line})"));
    }
    assert_silent(&uses_class("export class L implements K { n = 2; }"));
    assert_silent(&uses_class("export interface L extends K {}"));
}

#[test]
fn a_name_that_is_still_a_value_is_silent() {
    let using = format!("{IMPORT_E}\nexport const u = E.A;\n");
    for typed in [
        format!("export const E = {{ A: 'a', B: 'b' }} as const;\n{UNION}"),
        format!("{UNION}export function E() {{}}\n"),
        format!("{UNION}export namespace E {{ export const A = 'a'; }}\n"),
        format!("{UNION}const X = {{ A: 'a' }};\nexport {{ X as E }};\n"),
    ] {
        assert_silent(&case(ENUM, &typed, &using));
    }
    let class = "export interface K { n: number }\nexport class K { m = 1; }\n";
    let using = format!("{IMPORT_K}\nexport const u = new K();\n");
    assert_silent(&case(CLASS, class, &using));
}

#[test]
fn a_shadowed_name_is_silent() {
    for added in [
        "export const f = (E: any) => E.A;",
        "export function f() {\n  const E = pick();\n  return E.A;\n}",
        "export function f({ E }: any) {\n  return E.A;\n}",
        "export function f() {\n  enum E { A }\n  return E.A;\n}",
    ] {
        assert_silent(&uses_enum(added));
    }
}

#[test]
fn an_import_that_may_lead_elsewhere_is_silent() {
    for source in ["./b", "a", "@/a", "../a", "./a.mjs"] {
        let using = format!("import {{ E }} from '{source}';\n\nexport const u = E.A;\n");
        assert_silent(&case(ENUM, UNION, &using));
    }
    let using = format!("{IMPORT_E}\nexport const u = E.A;\n");
    // `./a` may be either file.
    let mut two = case(ENUM, UNION, &using);
    two.push(same("a/index.ts", ENUM));
    assert_silent(&two);
    // An `a.ts` outside the merge would win.
    let mut index = case(ENUM, UNION, &using);
    index[0].path = "a/index.ts";
    assert_silent(&index);
    let mut module = case(ENUM, UNION, &using);
    module[0].path = "a.mts";
    assert_silent(&module);
}

#[test]
fn a_break_the_merge_did_not_make_is_silent() {
    let using = format!("{IMPORT_E}\nexport const u = E.A;\n");
    // The typed side has a use of its own, in the same file or another one.
    let old = format!("{IMPORT_E}\nexport const v = E.B;\n");
    let more = format!("{old}\nexport const u = E.A;\n");
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", &old, &old, &more),
    ]);
    let mut moved = case(ENUM, UNION, &using);
    moved.push(file("w.ts", &using, &using, U));
    assert_silent(&moved);
    // The base is a type already.
    assert_silent(&case(UNION, "export type E = 'a';\n", &using));
    // One side makes both changes.
    assert_silent(&[
        file("a.ts", ENUM, UNION, ENUM),
        file("u.ts", U, &using, U),
    ]);
    // Both sides change the declaration.
    assert_silent(&[
        file("a.ts", ENUM, UNION, UNION),
        file("u.ts", U, U, &using),
    ]);
}

#[test]
fn a_doubtful_file_is_silent() {
    let type_only = "import type { E } from './a';\n\nexport const u = E.A;\n";
    assert_silent(&case(ENUM, UNION, type_only));
    assert_silent(&uses_enum("// @ts-ignore\nexport const u = E.A;"));
    assert_silent(&uses_enum("// @ts-expect-error\nexport const u = E.A;"));
    let mut declarations = uses_enum("export const u = E.A;");
    declarations[1].path = "u.d.ts";
    assert_silent(&declarations);
    // Another file may add the value to the module.
    let mut augmented = uses_enum("export const u = E.A;");
    let more = "import './a';\ndeclare module './a' {\n  const E: { A: 'a' };\n}\n";
    augmented.push(same("w.ts", more));
    assert_silent(&augmented);
}

#[test]
fn a_syntax_error_is_silent() {
    let broken = "\nfunction (((\n";
    let good = uses_enum("export const u = E.A;");
    for i in 0..good.len() {
        let mut files = good.clone();
        let f = &mut files[i];
        for text in [&mut f.base, &mut f.typed, &mut f.using] {
            text.push_str(broken);
        }
        for side in SIDES {
            let found = check(&files, side, false);
            assert!(found.is_empty(), "{found:#?}");
        }
    }
}
