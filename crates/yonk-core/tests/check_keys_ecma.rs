//! Bead yonk-99f0u: one side removes a key from a TypeScript or JavaScript
//! constant object, the other adds a use of `K.key`. Git merges both cleanly
//! and the result is broken. Every case checks git's own merged text, with
//! the removal on either side.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeOutcome};
use yonk_core::Language;

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Keeps the two sides' hunks apart.
const PADS: &str = "
function pad1() {
  one();
  two();
}

function pad2() {
  three();
}
";

const AB: &str = "export const K = {\n  a: 1,\n  b: 2,\n};\n";
const A: &str = "export const K = {\n  a: 1,\n};\n";
const USE: &str = "export function h() {\n  return K.b;\n}";

/// `git merge-file -p`, which must merge cleanly.
fn git_merge(base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-keys-ecma-{}-{}",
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

/// One file: base, the removing side and the using side.
struct File {
    path: &'static str,
    base: String,
    removing: String,
    using: String,
}

/// The file with the object: `before` becomes `after` on one side, the other
/// appends `added`.
fn object(path: &'static str, before: &str, after: &str, added: &str) -> File {
    let tail = if added.is_empty() {
        String::new()
    } else {
        format!("\n{added}\n")
    };
    File {
        path,
        base: format!("{before}{PADS}"),
        removing: format!("{after}{PADS}"),
        using: format!("{before}{PADS}{tail}"),
    }
}

/// A file that starts with `head`, to which only the using side adds `added`.
fn user(path: &'static str, head: &str, added: &str) -> File {
    object(path, head, head, added)
}

impl File {
    /// ours, theirs and git's merge, with `side` the removing one.
    fn sides(&self, side: MergeSide) -> (&str, &str, String) {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&self.removing, &self.using),
            MergeSide::Theirs => (&self.using, &self.removing),
        };
        (ours, theirs, git_merge(&self.base, ours, theirs))
    }
}

fn check_files(files: &[File], side: MergeSide) -> Vec<Finding> {
    let sides: Vec<_> = files.iter().map(|f| f.sides(side)).collect();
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
    check_merge(&versions)
}

/// Exactly one finding, for key `b` in the file at `path`, in both orders.
fn assert_broken(what: &str, files: &[File], path: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, "b", "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        assert!(f.message.contains("`K.b`"), "{what}: {}", f.message);
    }
}

fn assert_silent(what: &str, files: &[File]) {
    for side in SIDES {
        let found = check_files(files, side);
        assert!(found.is_empty(), "{what} ({side:?}): {found:?}");
    }
}

#[test]
fn the_beads_case_is_reported_once_and_stays_clean() {
    let f = object("x.ts", AB, A, USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let found = check(Language::TypeScript, &f.base, ours, theirs, &merged);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("b", Some(side)));

        // The finding never makes the merge worse than git's.
        let report = merge_files_report(
            Path::new("x.ts"),
            &f.base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap();
        match report.outcome {
            MergeOutcome::Clean(text) => assert_eq!(text, merged),
            other => panic!("{side:?}: {other:?}"),
        }
    }
}

#[test]
fn a_removed_key_the_other_side_uses_is_reported() {
    let wrap = |open: &str, close: &str| {
        (
            format!("const K = {open}{{\n  a: 1,\n  b: 2,\n}}{close};\n"),
            format!("const K = {open}{{\n  a: 1,\n}}{close};\n"),
        )
    };
    let cases = [
        ("x.ts", wrap("", ""), USE),
        ("x.ts", wrap("", ""), "one(K['b']);"),
        ("x.ts", wrap("", ""), "one((K)!.b);"),
        ("x.ts", wrap("", ""), "one(K.b.c, x ?? K.a);"),
        ("x.ts", wrap("", ""), "one(Object.keys(K), K.b);"),
        ("x.ts", wrap("", ""), "export { K };\none(K.b);"),
        ("x.ts", wrap("", " as const"), USE),
        ("x.ts", wrap("", " satisfies T"), USE),
        ("x.ts", wrap("", " as const satisfies T"), USE),
        ("x.ts", wrap("Object.freeze(", ")"), USE),
        ("x.ts", wrap("Object.freeze(", " as const)"), USE),
        ("x.ts", wrap("", ""), "export type B = typeof K.b;"),
        ("x.tsx", wrap("", ""), "const e = <p>{K.b}</p>;"),
        ("x.tsx", wrap("", ""), "const e = <K.b>x</K.b>;"),
        ("x.js", wrap("", ""), USE),
        ("x.js", wrap("Object.freeze(", ")"), USE),
    ];
    for (path, (before, after), added) in cases {
        let what = format!("{path}: {before}{added}");
        assert_broken(&what, &[object(path, &before, &after, added)], path);
    }
}

#[test]
fn every_way_to_write_a_key_is_read() {
    for (with, rest) in [
        ("  'b': 2,\n", "  a: 1,\n"),
        ("  b() {},\n", "  /* note */\n  a: 1,\n"),
        ("  b,\n", "  a,\n"),
        ("  b: () => 1,\n", "  'a-b': 1,\n"),
    ] {
        let before = format!("const K = {{\n{rest}{with}}};\n");
        let after = format!("const K = {{\n{rest}}};\n");
        assert_broken(&before, &[object("x.ts", &before, &after, USE)], "x.ts");
    }
}

#[test]
fn a_use_in_an_importing_file_is_reported_there() {
    for (home, importer, import, added) in [
        ("src/k.ts", "src/u.ts", "import { K } from './k';", USE),
        (
            "src/k.ts",
            "src/u.ts",
            "import { K as L } from './k';",
            "one(L.b);",
        ),
        ("src/k.ts", "src/u.ts", "import { K } from './k.js';", USE),
        ("dir/index.ts", "u.ts", "import { K } from './dir';", USE),
        ("k.ts", "a/b/u.tsx", "import { K } from '../../k';", USE),
        ("k.js", "u.js", "import { K } from './k.js';", USE),
        (
            "k.ts",
            "u.ts",
            "import type { K } from './k';",
            "type B = typeof K.b;",
        ),
    ] {
        let files = [
            object(home, AB, A, ""),
            user(importer, &format!("{import}\n"), added),
        ];
        assert_broken(import, &files, importer);
    }
    // Exported by a clause instead of on the declaration.
    let (before, after) = (AB.replace("export ", ""), A.replace("export ", ""));
    let files = [
        object(
            "k.ts",
            &format!("export {{ K }};\n{before}"),
            &format!("export {{ K }};\n{after}"),
            "",
        ),
        user("u.ts", "import { K } from './k';\n", USE),
    ];
    assert_broken("export clause", &files, "u.ts");
}

#[test]
fn a_use_that_is_not_of_the_lost_key_is_silent() {
    for added in [
        "one(other.b);",
        "one(K.a);",
        "one(K?.b);",
        "one(K?.['b']);",
        "one(K.b ?? 0);",
        "one((K.b as number) || 0);",
        "one(K.b?.c);",
        "K.b?.();",
        "one(typeof K.b === 'undefined');",
        // Shadowed.
        "function h(K) {\n  return K.b;\n}",
        "const h = K => K.b;",
        "function h() {\n  const K = two();\n  return K.b;\n}",
        "function h() {\n  const { K } = two();\n  return K.b;\n}",
        "function h() {\n  const { z: K } = two();\n  return K.b;\n}",
        "function h() {\n  class K {\n    static b = 1;\n  }\n  return K.b;\n}",
        "try {\n  two();\n} catch (K) {\n  one(K.b);\n}",
        // Written to, or out of sight.
        "K.b = 1;\none(K.b);",
        "(K.b as any) = 1;\none(K.b);",
        "[K.b] = two();\none(K.b);",
        "({ x: K.b } = two());\none(K.b);",
        "for (K.b of two()) one(K.b);",
        "K.b++;\none(K.b);",
        "delete K.b;\none(K.b);",
        "K[two()] = 1;\none(K.b);",
        "Object.assign(K, two());\none(K.b);",
        "const L = K;\none(K.b);",
        "one({ K }, K.b);",
        "if ('b' in K) one(K.b);",
        "export { K as Z };\none(K.b);",
    ] {
        assert_silent(added, &[object("x.ts", AB, A, added)]);
    }
}

#[test]
fn an_object_whose_keys_are_not_certain_is_silent() {
    let b = "  b: 2,\n";
    for (before, after) in [
        // The key moved into a spread.
        (AB.to_string(), AB.replace(b, "  ...rest,\n")),
        (AB.to_string(), AB.replace(b, "  [two()]: 2,\n")),
        (AB.replace("const", "let"), A.replace("const", "let")),
        (
            AB.replace("K =", "K: Record<string, number> ="),
            A.replace("K =", "K: Record<string, number> ="),
        ),
        (
            AB.replace("};", "} as Record<string, number>;"),
            A.replace("};", "} as Record<string, number>;"),
        ),
        (AB.replace("a: 1", "...rest"), A.replace("a: 1", "...rest")),
        (AB.replace("a: 1", "1: 1"), A.replace("a: 1", "1: 1")),
        (
            AB.replace("a: 1", "a() { this.b = 3; }"),
            A.replace("a: 1", "a() { this.b = 3; }"),
        ),
        // Still there.
        (
            AB.to_string(),
            "export const K = {\n  b: 2,\n  a: 1,\n};\n".into(),
        ),
        (AB.to_string(), AB.replace(b, "  b: 3,\n")),
        (AB.to_string(), AB.replace(b, "  'b': 2,\n")),
    ] {
        let what = format!("{before}{after}");
        assert_silent(&what, &[object("x.ts", &before, &after, USE)]);
    }
    let with = AB.replace("b: 2", "toString: two");
    assert_silent("toString", &[object("x.ts", &with, A, "one(K.toString);")]);
}

#[test]
fn a_problem_the_merge_did_not_cause_is_silent() {
    // Base already lacks the key and uses it.
    let broken = format!("{A}one(K.b);\n");
    let after = broken.replace("a: 1", "a: 3");
    assert_silent("base", &[object("x.ts", &broken, &after, USE)]);
    // The removing side still uses the key itself.
    let before = format!("{AB}one(K.b);\n");
    let after = format!("{A}one(K.b);\n");
    assert_silent("removing side", &[object("x.ts", &before, &after, USE)]);
    // The same, in another file.
    let import = "import { K } from './k';\n";
    let files = [
        object("k.ts", AB, A, USE),
        user("u.ts", &format!("{import}one(K.b);\n"), "two();"),
    ];
    assert_silent("removing side, importer", &files);
}

#[test]
fn another_module_or_an_importer_that_writes_is_silent() {
    for (head, added) in [
        ("import { K } from './other';", USE),
        ("import { K } from 'k';", USE),
        ("import { K } from '../../k';", USE),
        ("import { J as K } from './k';", USE),
        (
            "import { K } from './k';",
            "Object.assign(K, two());\none(K.b);",
        ),
        ("import { K as L } from './k';", "L.b = 1;\none(L.b);"),
        ("import { K } from './k';", "function h(K) {}\none(K.b);"),
    ] {
        let files = [
            object("k.ts", AB, A, ""),
            user("u.ts", &format!("{head}\n"), added),
        ];
        assert_silent(&format!("{head} {added}"), &files);
    }
    // The object is not exported, so the import is of something else.
    let files = [
        object(
            "k.ts",
            &AB.replace("export ", ""),
            &A.replace("export ", ""),
            "",
        ),
        user("u.ts", "import { K } from './k';\n", USE),
    ];
    assert_silent("not exported", &files);
}

#[test]
fn a_write_in_any_file_silences_the_declaring_file() {
    for (head, added) in [
        ("import { K } from './k';", "Object.assign(K, two());"),
        // Through a barrel file.
        ("import { K } from './barrel';", "K.b = 1;"),
        ("import * as m from './k';", "m.K.b = 1;"),
        ("import * as m from './k';", "Object.assign(m.K, two());"),
        ("const { K } = require('./k');", "K.b = 1;"),
        ("const { K: L } = require('./k');", "L.b = 1;"),
        ("export { K as Z } from './k';", "two();"),
    ] {
        let files = [
            object("k.ts", AB, A, USE),
            user("u.ts", &format!("{head}\n"), added),
        ];
        assert_silent(&format!("{head} {added}"), &files);
    }
    // One that only reads does not.
    let files = [
        object("k.ts", AB, A, USE),
        user("u.ts", "import * as m from './k';\n", "one(m.K.a);"),
    ];
    assert_broken("reading importer", &files, "k.ts");
}

#[test]
fn a_file_that_cannot_be_read_silences_the_key() {
    let f = object("x.ts", AB, A, USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        // Conflict markers in the file itself.
        let marked = format!("{merged}<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n");
        let found = check(Language::TypeScript, &f.base, ours, theirs, &marked);
        assert!(found.is_empty(), "{found:?}");
        // An unreadable file that may give the object its key.
        for (text, count) in [("K.b = 1", 0), ("K.c = 1", 1)] {
            let found = check_merge(&[
                FileVersions {
                    path: "x.ts",
                    base: &f.base,
                    ours,
                    theirs,
                    merged: &merged,
                },
                FileVersions {
                    path: "app.vue",
                    base: "",
                    ours: text,
                    theirs: text,
                    merged: text,
                },
            ]);
            assert_eq!(found.len(), count, "{text}: {found:?}");
        }
    }
}

// Bead yonk-z9wn5.15: an indexed access type of a member the other side
// removed from an interface or type alias.

const T_AB: &str = "export interface T {\n  a: string;\n  b: number;\n}\n";
const T_A: &str = "export interface T {\n  a: string;\n}\n";
const T_USE: &str = "export type U = T['b'];";

/// The types generated from an API, with one response called `name`.
fn api(name: &str) -> String {
    format!(
        "export interface paths {{\n  '/platform/analytics': {{\n    get: operations['run'];\n  }};\n}}\n\
         export interface components {{\n  schemas: {{\n    /** @description Rows */\n    {name}: {{\n      \
         error?: string;\n      result?: unknown[];\n    }};\n    'Other-Response': {{ id: number }};\n  }};\n  \
         responses: never;\n}}\n\
         export interface operations {{\n  run: {{\n    responses: {{\n      200: {{\n        content: {{\n          \
         'application/json': components['schemas']['{name}'];\n        }};\n      }};\n    }};\n  }};\n}}\n"
    )
}

const API: &str = "packages/api-types/types/platform.d.ts";
const API_USER: &str = "apps/studio/data/logs.test.tsx";
const API_IMPORT: &str = "import type { platformComponents } from 'api-types';\n";
const API_USE: &str =
    "type AnalyticsResponse = platformComponents['schemas']['AnalyticsResponse'];";

/// supabase, repaired in 510475401896: the member is renamed in the generated
/// types, and a new test names the old one through the package, whose
/// `index.ts` exports `components` of `platform.d.ts` as `platformComponents`.
fn real_case() -> Vec<File> {
    let (before, after) = (api("AnalyticsResponse"), api("AnalyticsResponse_Output"));
    vec![
        object(API, &before, &after, ""),
        user(API_USER, API_IMPORT, API_USE),
    ]
}

/// Exactly one finding, for a lookup shown as `shown` in the file at `path`.
fn assert_lookup(what: &str, files: &[File], path: &str, symbol: &str, shown: &str) {
    for side in SIDES {
        let found = check_files(files, side);
        assert_eq!(found.len(), 1, "{what} ({side:?}): {found:?}");
        let f = &found[0];
        assert_eq!(f.kind, FindingKind::BrokenReference, "{what}");
        assert_eq!(f.symbol, symbol, "{what}");
        assert_eq!(f.side, Some(side), "{what}");
        assert_eq!(f.path.as_deref(), Some(path), "{what}");
        let shown = format!("`{shown}` was renamed or deleted by ");
        assert!(f.message.contains(&shown), "{what}: {}", f.message);
    }
}

/// A file that all versions have as `text`.
fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.into(),
        removing: text.into(),
        using: text.into(),
    }
}

#[test]
fn the_real_lookup_of_a_renamed_schema_is_reported() {
    let shown = "platformComponents['schemas']['AnalyticsResponse']";
    let mut files = real_case();
    assert_lookup("real", &files, API_USER, "AnalyticsResponse", shown);
    // A file that can't be read names only the new member.
    files.push(same(
        "platform.vue",
        "schemas: { AnalyticsResponse_Output: { a: 1 } }",
    ));
    assert_lookup("opaque", &files, API_USER, "AnalyticsResponse", shown);
}

#[test]
fn a_lookup_of_a_member_another_file_still_declares_is_silent() {
    for (path, text) in [
        (
            "types/platform.d.ts",
            "export interface platform {\n  schemas: { AnalyticsResponse: string };\n}\n",
        ),
        (
            "types/more.d.ts",
            "declare module 'x' {\n  interface More {\n    schemas: { 'AnalyticsResponse': string };\n  }\n}\n",
        ),
        // One that may have it: the alias the user imports.
        (
            "types/index.ts",
            "export type platformComponents = components & Extra;\n",
        ),
        ("platform.vue", "schemas: { AnalyticsResponse: 1 }"),
        ("broken.ts", "type = { schemas: { AnalyticsResponse: ("),
    ] {
        let mut files = real_case();
        files.push(same(path, text));
        assert_silent(text, &files);
    }
    // One key: only a declaration of the same name counts.
    let more = |text: &str| [object("x.ts", T_AB, T_A, T_USE), same("m.ts", text)];
    assert_silent(
        "augmented",
        &more("declare module './x' {\n  interface T {\n    b: number;\n  }\n}\n"),
    );
    assert_silent("extended", &more("interface T extends V {}\n"));
    assert_lookup(
        "other type",
        &more("interface V {\n  b: number;\n}\n"),
        "x.ts",
        "b",
        "T['b']",
    );
}

#[test]
fn a_lookup_in_the_declaring_file_is_reported() {
    let alias = |s: &str| {
        s.replace("interface T {", "type T = {")
            .replace("}\n", "};\n")
    };
    let renamed = T_AB.replace("b:", "c:");
    let (alias_ab, alias_a) = (alias(T_AB), alias(T_A));
    let (plain_ab, plain_a) = (T_AB.replace("export ", ""), T_A.replace("export ", ""));
    for (before, after, added) in [
        (T_AB, T_A, T_USE),
        (T_AB, &renamed, T_USE),
        (T_AB, T_A, "export type U = T[\"b\"];"),
        (T_AB, T_A, "export type U = T[/* c */ 'b'];"),
        (T_AB, T_A, "export type U = T[\n  'b'\n];"),
        (T_AB, T_A, "export type U = Array<Partial<T['b']>>;"),
        (T_AB, T_A, "export type U = T['b'][];"),
        (T_AB, T_A, "export function f(x: T['b']): void {}"),
        (T_AB, T_A, "const u = one() as T['b'];"),
        (T_AB, T_A, "// About T.\nexport type U = T['b'];"),
        (
            T_AB,
            T_A,
            "// @ts-ignore\none();\n/* About\n  T. */\nexport type U = T['b'];",
        ),
        (T_AB, T_A, "type U = 'a' extends keyof T ? T['b'] : never;"),
        (T_AB, T_A, "type U = 'b' extends keyof V ? never : T['b'];"),
        (&alias_ab, &alias_a, T_USE),
        (&plain_ab, &plain_a, T_USE),
    ] {
        let what = format!("{before}{after}{added}");
        let f = [object("x.ts", before, after, added)];
        assert_lookup(&what, &f, "x.ts", "b", "T['b']");
    }
    // Two uses are one finding.
    let f = [object("x.ts", T_AB, T_A, "type U = [T['b'], T['b']];")];
    for side in SIDES {
        let found = check_files(&f, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("2 uses"), "{found:?}");
    }
}

#[test]
fn a_lookup_in_an_importing_file_is_reported() {
    for (home, importer, import, root) in [
        ("k.ts", "u.ts", "import { T } from './k';", "T"),
        ("k.ts", "u.ts", "import type { T } from './k';", "T"),
        ("k.ts", "u.ts", "import { type T as V } from './k';", "V"),
        ("k.ts", "a/u.tsx", "import { T } from '../k.js';", "T"),
        ("t/k.d.ts", "u.ts", "import { T } from './t/k';", "T"),
        ("t/index.d.ts", "u.ts", "import { T } from './t';", "T"),
    ] {
        let files = [
            object(home, T_AB, T_A, ""),
            user(
                importer,
                &format!("{import}\n"),
                &format!("type U = {root}['b'];"),
            ),
        ];
        assert_lookup(import, &files, importer, "b", &format!("{root}['b']"));
    }
    let clause = |s: &str| format!("export type {{ T }};\n{}", s.replace("export ", ""));
    let files = [
        object("k.ts", &clause(T_AB), &clause(T_A), ""),
        user("u.ts", "import { T } from './k';\n", T_USE),
    ];
    assert_lookup("export clause", &files, "u.ts", "b", "T['b']");
}

/// The API's types lose a member in the file at `home`, and the file at
/// `importer` adds a lookup of it in `root`, which `import` imports.
fn api_files(home: &'static str, importer: &'static str, import: &str, root: &str) -> Vec<File> {
    let (before, after) = (api("AnalyticsResponse"), api("AnalyticsResponse_Output"));
    let added = API_USE.replace("platformComponents", root);
    vec![
        object(home, &before, &after, ""),
        user(importer, &format!("{import}\n"), &added),
    ]
}

#[test]
fn a_lookup_through_a_package_or_alias_that_leads_home_is_reported() {
    let v1 = "packages/api-types/types/api-v1.d.ts";
    let db = "apps/a/types/db.ts";
    let user = "apps/a/lib/x.ts";
    for (home, importer, import, root) in [
        // The barrel of a package.
        (
            v1,
            API_USER,
            "import { apiV1Components as C } from 'api-types';",
            "C",
        ),
        (
            v1,
            API_USER,
            "import { components } from 'api-types';",
            "components",
        ),
        (
            v1,
            API_USER,
            "import { components } from '@x/api-types';",
            "components",
        ),
        // The file itself.
        (
            v1,
            API_USER,
            "import { components } from 'api-types/types/api-v1';",
            "components",
        ),
        // An alias inside one app.
        (
            db,
            user,
            "import { components } from '@/types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '@/types/db.js';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '~/types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { components } from '#types/db';",
            "components",
        ),
        (
            db,
            user,
            "import { dbComponents } from '@/types';",
            "dbComponents",
        ),
        (
            "src/types/db.ts",
            "src/lib/x.ts",
            "import { components } from '@/types/db';",
            "components",
        ),
    ] {
        let files = api_files(home, importer, import, root);
        let shown = format!("{root}['schemas']['AnalyticsResponse']");
        assert_lookup(import, &files, importer, "AnalyticsResponse", &shown);
    }
}

#[test]
fn a_lookup_through_a_package_or_alias_that_may_lead_elsewhere_is_silent() {
    // Another file of the package has the type: `platform.d.ts`, unchanged.
    let v1 = "packages/api-types/types/api-v1.d.ts";
    for import in [
        "import type { platformComponents } from 'api-types';",
        "import type { components as platformComponents } from 'api-types/types/platform';",
        // A file, not a barrel, that has no such name.
        "import type { apiV1Components as platformComponents } from 'api-types/types/api-v1';",
    ] {
        let files = api_files(v1, API_USER, import, "platformComponents");
        assert_silent(import, &files);
    }
    // Another app's file.
    for home in ["apps/a/types/db.ts", "types/db.ts"] {
        for source in [
            "@/types/db",
            "@/types",
            "~/types/db",
            "#types/db",
            "types/db",
            "types",
            "db",
            "@acme/db",
        ] {
            let import = format!("import {{ components }} from '{source}';");
            let files = api_files(home, "apps/b/lib/x.ts", &import, "components");
            assert_silent(&format!("{home}: {import}"), &files);
        }
    }
    // A package of another workspace, and a file beside the packages.
    let import = "import { components } from 'db';";
    for home in ["old/packages/db/index.ts", "packages/db.ts"] {
        let files = api_files(home, "apps/b/lib/x.ts", import, "components");
        assert_silent(home, &files);
    }
}

#[test]
fn a_type_whose_members_are_not_certain_is_silent() {
    let b = "  b: number;\n";
    let both = |from: &str, to: &str| (T_AB.replace(from, to), T_A.replace(from, to));
    for (before, after) in [
        both("T {", "T extends V {"),
        both("  a:", "  [key: string]: unknown;\n  a:"),
        both("  a:", "  [one]: string;\n  a:"),
        both("  a:", "  (): void;\n  a:"),
        both("  a:", "  1: string;\n  a:"),
        // Moved to where it can't be seen.
        (T_AB.into(), T_A.replace("T {", "T extends V {")),
        (
            T_AB.into(),
            "export type T = V & {\n  a: string;\n};\n".into(),
        ),
        (
            T_AB.into(),
            format!("{T_A}export interface T {{\n  b: number;\n}}\n"),
        ),
        (
            T_AB.into(),
            format!("{T_A}export class T {{\n  b = 1;\n}}\n"),
        ),
        // Still there.
        (
            T_AB.into(),
            "export interface T {\n  b: number;\n  a: string;\n}\n".into(),
        ),
        (T_AB.into(), T_AB.replace(b, "  'b': number;\n")),
        (T_AB.into(), T_AB.replace(b, "  b?(): void;\n")),
        // Not a top-level type.
        (
            format!("declare module 'm' {{\n{T_AB}}}\n"),
            format!("declare module 'm' {{\n{T_A}}}\n"),
        ),
    ] {
        let what = format!("{before}{after}");
        assert_silent(&what, &[object("x.ts", &before, &after, T_USE)]);
    }
    let with = T_AB.replace("b:", "toString:");
    let f = object("x.ts", &with, T_A, "type U = T['toString'];");
    assert_silent("toString", &[f]);
    // The object around the member is not certain.
    let api = |s: &str| {
        api(s).replace(
            "  };\n  responses: never;",
            "  } & Extra;\n  responses: never;",
        )
    };
    let files = [
        object(
            API,
            &api("AnalyticsResponse"),
            &api("AnalyticsResponse_Output"),
            "",
        ),
        user(API_USER, API_IMPORT, API_USE),
    ];
    assert_silent("schemas & Extra", &files);
}

#[test]
fn a_lookup_that_is_not_of_the_lost_member_is_silent() {
    for added in [
        "type U = T['a'];",
        "type U = T['a' | 'b'];",
        "type U = V['b'];",
        "type U = ns.T['b'];",
        "type U = T[V];",
        "one(x['b']);",
        "one(T['b']);",
        "one(\"T['b']\");",
        "one(`T['b']`);",
        "// type U = T['b'];",
        "/** {@link T['b']} */\nfunction h() {}",
        // Shadowed.
        "function h<T>(x: T['b']) {}",
        "type U<T extends V> = T['b'];",
        "type U<V> = V extends (infer T)[] ? T['b'] : never;",
        "function h() {\n  type T = { 'b': 1 };\n  let x: T['b'];\n}",
        "namespace N {\n  export class T {}\n  type U = T['b'];\n}",
        // Its error is turned off.
        "// @ts-expect-error gone\ntype U = T['b'];",
        "// @ts-ignore\n// Why.\n\ntype U = T['b'];",
        "// @ts-nocheck\ntype U = T['b'];",
        "/* @ts-ignore */\ntype U = T['b'];",
        "/*\n  Why.\n  @ts-expect-error gone\n*/\ntype U = T['b'];",
        "/* @ts-expect-error\n  gone\n  for now */\ntype U = T['b'];",
        // Asked for first.
        "type U = 'b' extends keyof T ? T['b'] : never;",
        "type U = 'b' extends keyof T ? Array<T['b']> : never;",
    ] {
        assert_silent(added, &[object("x.ts", T_AB, T_A, added)]);
    }
}

#[test]
fn a_lookup_through_an_unclear_import_is_silent() {
    for import in [
        "import { T } from './other';",
        "import { V as T } from './k';",
        "import T from './k';",
        "import * as T from './k';",
        "import { default as T } from './k';",
        // A package, with one key.
        "import { T } from 'k';",
        "import { T } from '@/k';",
        "one();",
    ] {
        let files = [
            object("src/k.ts", T_AB, T_A, ""),
            user("src/u.ts", &format!("{import}\n"), T_USE),
        ];
        assert_silent(import, &files);
    }
    let import = "import { T } from './k';\n";
    for (what, from, to) in [
        ("not exported", "export ", ""),
        ("default export", "export ", "export default "),
    ] {
        let files = [
            object("k.ts", &T_AB.replace(from, to), &T_A.replace(from, to), ""),
            user("u.ts", import, T_USE),
        ];
        assert_silent(what, &files);
    }
    let files = [
        object("k.ts", T_AB, T_A, ""),
        same("barrel.ts", "export * from './k';\n"),
        user("u.ts", "import { T } from './barrel';\n", T_USE),
    ];
    assert_silent("relative barrel", &files);
    for import in [
        "import type { platformComponents } from '@octokit/openapi-types';\n",
        "import type { platformComponents } from 'types/api-types';\n",
        "import type { platformComponents } from 'api';\n",
        "import platformComponents from 'api-types';\n",
        "import * as platformComponents from 'api-types';\n",
        "import { default as platformComponents } from 'api-types';\n",
    ] {
        let mut files = real_case();
        files[1] = user(API_USER, import, API_USE);
        assert_silent(import, &files);
    }
    let private = |s: &str| api(s).replace("export interface components", "interface components");
    let mut files = real_case();
    files[0] = object(
        API,
        &private("AnalyticsResponse"),
        &private("AnalyticsResponse_Output"),
        "",
    );
    assert_silent("package, not exported", &files);
}

#[test]
fn a_broken_lookup_the_merge_did_not_cause_is_silent() {
    // The removing side has the lookup itself.
    let (before, after) = (format!("{T_AB}{T_USE}\n"), format!("{T_A}{T_USE}\n"));
    let added = "type W = T['b'];";
    assert_silent("same file", &[object("x.ts", &before, &after, added)]);
    let wrapped = T_USE.replace("'b'", "\n  'b'\n");
    let (before, after) = (format!("{T_AB}{wrapped}\n"), format!("{T_A}{wrapped}\n"));
    assert_silent("wrapped", &[object("x.ts", &before, &after, added)]);
    let import = "import { T } from './k';\n";
    let files = [
        object("k.ts", T_AB, T_A, added),
        user("u.ts", &format!("{import}{T_USE}\n"), ""),
    ];
    assert_silent("another file", &files);
    // Base already lacked the member.
    let after = T_A.replace("string", "number");
    assert_silent("base", &[object("x.ts", T_A, &after, T_USE)]);
}

#[test]
fn odd_lookups_do_not_panic() {
    let deep = format!("type U = T{};", "['b']".repeat(50));
    for added in [
        "type U = T[''];",
        "type U = T['\\x62'];",
        "type U = T['é'];",
    ] {
        assert_silent(added, &[object("x.ts", T_AB, T_A, added)]);
    }
    // Its innermost part is the lost member.
    let f = [object("x.ts", T_AB, T_A, &deep)];
    assert_lookup("deep", &f, "x.ts", "b", "T['b']");
    // Conflict markers in the declaring file.
    let f = object("x.ts", T_AB, T_A, T_USE);
    for side in SIDES {
        let (ours, theirs, merged) = f.sides(side);
        let marked = format!("{merged}<<<<<<< ours\none();\n=======\ntwo();\n>>>>>>> theirs\n");
        let found = check(Language::TypeScript, &f.base, ours, theirs, &marked);
        assert!(found.is_empty(), "{found:?}");
    }
}
