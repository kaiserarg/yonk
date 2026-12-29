//! Bead yonk-1lp83.136: one side makes a TypeScript import type-only, the
//! other adds a computed key `[K.x]` of an object literal, or `await K`. Every
//! case runs with the type-only side on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const VALUE: &str = "import { K } from \"./k\";\n";
const TYPE: &str = "import type { K } from \"./k\";\n";

/// Keeps the two sides' hunks apart.
const PADS: &str = "
export function a(k: number) {
  return 1;
}

export const mid = 1;
export const mid2 = 2;

";

/// The three inputs of a merge of one file, and the `k.ts` it imports.
#[derive(Clone)]
struct Case {
    path: &'static str,
    k: &'static str,
    base: String,
    /// The side that makes the import type-only.
    typed: String,
    /// The side that adds the use.
    using: String,
}

/// One side makes the import of `K` type-only, the other appends `added`.
fn adds(added: &str) -> Case {
    Case {
        path: "b.ts",
        k: "export class K {}\n",
        base: format!("{VALUE}{PADS}"),
        typed: format!("{TYPE}{PADS}"),
        using: format!("{VALUE}{PADS}{added}\n"),
    }
}

fn parses(path: &str, text: &str) -> bool {
    let lang = Language::from_path(Path::new(path)).unwrap();
    let tree = parse_entities(lang, text);
    tree.is_ok()
}

/// What [`check_merge`] finds in the clean line merge, with `side` the one that
/// makes the import type-only, beside an unchanged-by-the-merge `k.ts`.
fn findings(c: &Case, side: MergeSide) -> Vec<Finding> {
    let (ours, theirs) = match side {
        MergeSide::Ours => (&c.typed, &c.using),
        MergeSide::Theirs => (&c.using, &c.typed),
    };
    let merged = merge_lines(&c.base, ours, theirs, &Labels::default());
    assert!(merged.is_clean(), "conflicts:\n{}", merged.text);
    for text in [&c.base, ours, theirs, &merged.text] {
        assert!(parses(c.path, text), "does not parse:\n{text}");
    }
    let k = c.k;
    check_merge(&[
        FileVersions {
            path: "k.ts",
            base: k,
            ours: k,
            theirs: k,
            merged: k,
        },
        FileVersions {
            path: c.path,
            base: &c.base,
            ours,
            theirs,
            merged: &merged.text,
        },
    ])
}

fn name(side: MergeSide) -> &'static str {
    match side {
        MergeSide::Ours => "ours",
        MergeSide::Theirs => "theirs",
    }
}

/// Exactly one finding, for `symbol`, whose message ends in `added`.
#[track_caller]
fn assert_reported(c: &Case, symbol: &str, added: &str) {
    for (side, other) in [(SIDES[0], SIDES[1]), (SIDES[1], SIDES[0])] {
        let want = Finding {
            path: Some(c.path.to_string()),
            // `yonk check` exits 2 for every kind but `BothEdited`.
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!(
                "{} made the import of `{symbol}` type-only, but {} added {added}",
                name(side),
                name(other)
            ),
        };
        assert_eq!(findings(c, side), [want], "{}", c.using);
    }
}

#[track_caller]
fn assert_silent(c: &Case) {
    for side in SIDES {
        let found = findings(c, side);
        assert!(found.is_empty(), "{found:#?}\n{}\n{}", c.typed, c.using);
    }
}

#[test]
fn smallest_case() {
    let text = |import: &str, added: &str| {
        format!(
            "{import}
export type T = typeof K;
export const v = 1;
export const w = 2;
export const n = 0;
{added}"
        )
    };
    let (value, typed) = ("import { K } from './k';", "import type { K } from './k';");
    let c = Case {
        path: "u.ts",
        k: "export const K = { x: 'q' };\n",
        base: text(value, ""),
        typed: text(typed, ""),
        using: text(value, "export const o = { [K.x]: 1 };\n"),
    };
    assert_reported(&c, "K", "`K.x`");
}

#[test]
fn object_keys_and_await_are_reported() {
    for (added, quote) in [
        ("f({ [K.x]: 1 });", "`K.x`"),
        ("f({ [K]: 1 });", "`[K]`"),
        ("f({ [K.x]() { return 1; } });", "`K.x`"),
        ("f({ a: { [K.x]: 1 } });", "`K.x`"),
        ("const p = await K;", "`await K`"),
    ] {
        assert_reported(&adds(added), "K", quote);
    }
}

#[test]
fn a_key_in_a_type_is_no_value_use() {
    for added in [
        "export type T = { [K.x]: string };",
        "interface I { [K.x]: string }",
        "declare const d: { [K.x]: string };",
        "declare class D { [K.x]: string }",
        "declare namespace N { const q = { [K.x]: 1 }; }",
        "abstract class A { abstract [K.x]: string; }",
    ] {
        assert_silent(&adds(added));
        // It is read as harmless, and does not hide a real use.
        assert_reported(&adds(&format!("{added}\nnew K();")), "K", "`new K()`");
    }
}

#[test]
fn other_keys_are_left_alone() {
    for added in [
        "class C { [K.x] = 1 }",
        "class C { [K] = 1 }",
        "const { [K.x]: a } = o;",
        "export type T = { [K]: string };",
    ] {
        assert_silent(&adds(added));
    }
}

#[test]
fn a_name_that_may_be_shadowed_is_left_alone() {
    for added in [
        "function g(K: any) { return { [K.x]: 1 }; }",
        "const g = (K: any) => ({ [K.x]: 1 });",
        "function g() { const K = pick(); return { [K.x]: 1 }; }",
        "for (const K of all) { f({ [K.x]: 1 }); }",
        "async function g(K: any) { return await K; }",
        "enum E { K = 1, B = f({ [K]: 1 }) }",
    ] {
        assert_silent(&adds(added));
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_not_reported() {
    for use_ in ["f({ [K.x]: 1 });", "await K;"] {
        let good = adds(use_);
        let used = |text: &str| text.replace("mid = 1;", &format!("mid = 1; {use_}"));
        // One side makes both changes, the other none, or an unrelated one.
        for using in [good.base.clone(), format!("{}f();\n", good.base)] {
            assert_silent(&Case {
                typed: used(&good.typed),
                using,
                ..good.clone()
            });
        }
        // The base already has both.
        let both = good.using.replace(VALUE, TYPE);
        assert_silent(&Case {
            base: both.clone(),
            typed: both.replace("return 1", "return 2"),
            using: format!("{both}f();\n"),
            ..good.clone()
        });
        // The type-only side still has a use of its own.
        assert_silent(&Case {
            base: used(&good.base),
            typed: used(&good.typed),
            using: format!("{}f(K);\n", used(&good.base)),
            ..good
        });
    }
}
