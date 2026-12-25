//! Bead yonk-67xo8: one side makes a TypeScript import type-only, the other
//! adds a use of the name as a value. Git merges both cleanly and the result
//! does not compile. Every case runs with the type-only side on either side.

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

/// The three inputs of a merge of one file.
#[derive(Clone)]
struct Case {
    path: &'static str,
    base: String,
    /// The side that makes the import type-only.
    typed: String,
    /// The side that adds the use.
    using: String,
}

/// `value` becomes `type_only` on one side, the other appends `added`.
fn case(path: &'static str, value: &str, type_only: &str, added: &str) -> Case {
    Case {
        path,
        base: format!("{value}{PADS}"),
        typed: format!("{type_only}{PADS}"),
        using: format!("{value}{PADS}{added}\n"),
    }
}

/// [`case`] for `import { K }` in `b.ts`.
fn adds(added: &str) -> Case {
    case("b.ts", VALUE, TYPE, added)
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
    let k = "export class K {}\n";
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
fn import_became_type_only() {
    let text = |import: &str, z: &str| {
        format!(
            "{import}
export function a(k: K) {{
  return 1;
}}

export const mid = 1;
export const mid2 = 2;

export function z() {{
  return {z};
}}
"
        )
    };
    let c = Case {
        path: "b.ts",
        base: text(VALUE, "1"),
        typed: text(TYPE, "1"),
        using: text(VALUE, "new K()"),
    };
    assert_reported(&c, "K", "`new K()`");
}

#[test]
fn typeof_in_an_expression_is_a_value_use() {
    let text = |import: &str, result: &str| {
        format!(
            "{import}export function f(k: K) {{
  return k;
}}

export function g(x: unknown) {{
  return {result};
}}
"
        )
    };
    let c = Case {
        path: "u.ts",
        base: text(VALUE, "x"),
        typed: text(TYPE, "x"),
        using: text(VALUE, "typeof K === typeof x"),
    };
    assert_reported(&c, "K", "`typeof K`");
}

#[test]
fn every_form_of_import_is_read() {
    let rows = [
        (VALUE, "import { type K } from \"./k\";\n", "K"),
        (
            "import {\n  J,\n  K,\n} from \"./k\";\n",
            "import {\n  J,\n  type K,\n} from \"./k\";\n",
            "K",
        ),
        (
            "import { K as L } from \"./k\";\n",
            "import type { K as L } from \"./k\";\n",
            "L",
        ),
        (
            "import { K as L } from \"./k\";\n",
            "import { type K as L } from \"./k\";\n",
            "L",
        ),
        (
            "import K from \"./k\";\n",
            "import type K from \"./k\";\n",
            "K",
        ),
        (
            "import * as K from \"./k\";\n",
            "import type * as K from \"./k\";\n",
            "K",
        ),
        (
            "import K = require(\"./k\");\n",
            "import type K = require(\"./k\");\n",
            "K",
        ),
    ];
    for (value, type_only, local) in rows {
        let c = case(
            "b.ts",
            value,
            type_only,
            &format!("export const made = new {local}();"),
        );
        assert_reported(&c, local, &format!("`new {local}()`"));
    }
}

#[test]
fn every_kind_of_value_use_is_reported() {
    let rows = [
        ("b.ts", "K.make();", "`K.make`"),
        ("b.ts", "class C extends K {}", "`extends K`"),
        ("b.ts", "class C extends K<string> {}", "`extends K<string>`"),
        ("b.ts", "f(mid instanceof K);", "`mid instanceof K`"),
        ("b.ts", "f(K);", "`f(K)`"),
        ("b.ts", "f({ K });", "`{ K }`"),
        ("b.ts", "f([K]);", "`[K]`"),
        ("b.ts", "f({ k: K });", "`k: K`"),
        ("b.ts", "const k = K;", "`k = K`"),
        ("b.ts", "const k = () => K;", "`() => K`"),
        ("b.ts", "@K\nclass C {}", "`@K`"),
        ("b.ts", "f(typeof K === typeof mid);", "`typeof K`"),
        ("b.ts", "f(typeof K);", "`typeof K`"),
        ("b.tsx", "const t = typeof K;", "`typeof K`"),
        ("b.tsx", "const e = <K />;", "`<K />`"),
        ("b.tsx", "const e = <K>x</K>;", "`<K>`"),
        // Too long to quote, or on more than one line.
        ("b.ts", "f(\n  K,\n);", "a value use of `K`"),
        (
            "b.ts",
            "register(\"a name that makes this call far too long to quote\", K);",
            "a value use of `K`",
        ),
    ];
    for (path, added, quoted) in rows {
        assert_reported(&case(path, VALUE, TYPE, added), "K", quoted);
    }
}

#[test]
fn a_type_position_is_no_value_use() {
    let rows = [
        "export function g(k: K) {}",
        "export let ks: K[] = [];",
        "export let k = mid as K;",
        "export let k: typeof K;",
        "export let k: typeof K.x;",
        "f<typeof K>(mid);",
        "export let k = mid as typeof K;",
        "export type T = typeof K extends string ? 1 : 2;",
        "export type T = { [K.x]: string };",
        "interface I extends K {}",
        "interface I extends K.Inner {}",
        "class C implements K {}",
        "export { K };",
    ];
    for added in rows {
        assert_silent(&adds(added));
        // Not because of something else in it: a real use is still seen.
        assert_reported(&adds(&format!("{added}\nnew K();")), "K", "`new K()`");
    }
}

#[test]
fn a_second_value_import_keeps_the_name() {
    let second = "import { K } from \"./other\";\n";
    let typed = format!("{TYPE}{second}");
    assert_silent(&case("b.ts", VALUE, &typed, "new K();"));
    // The side that adds the use adds the import too.
    assert_silent(&adds(&format!("{second}new K();")));
}

#[test]
fn an_uncertain_name_or_file_is_left_alone() {
    let rows = [
        "function g(K: any) {\n  return new K();\n}",
        "function g() {\n  const K = pick();\n  return new K();\n}",
        "function g() {\n  class K {}\n  return new K();\n}",
        "function g({ K }: any) {\n  return new K();\n}",
        "for (const K of all) {\n  new K();\n}",
        "function g() {\n  enum K { A }\n  return new K();\n}",
        // In an enum, `K` is the member.
        "export enum E { K, B = K | 1 }",
        "enum E { K = 1, B = f(K) }",
        "enum E { \"K\", B = K | 1 }",
        "enum E { K }\nenum E { B = K | 1 }",
        "try {\n  f();\n} catch (K) {\n  new K();\n}",
        "export const g = (K: any) => new K();",
        "function g(K: any) {\n  return typeof K === typeof mid;\n}",
        "function g() {\n  const K = pick();\n  return typeof K;\n}",
        "export const g = (K: any) => typeof K;",
        "enum E { K = 1, B = f(typeof K) }",
        "// @ts-ignore\nf(typeof K);",
        "declare class X extends K {}",
        "// @ts-ignore\nnew K();",
        "// @ts-expect-error\nnew K();",
    ];
    for added in rows {
        assert_silent(&adds(added));
    }
    assert_silent(&case("b.d.ts", VALUE, TYPE, "export const k = new K();"));
}

#[test]
fn a_file_with_a_syntax_error_is_left_alone() {
    let c = adds("new K();\nfunction (((");
    for (ours, theirs) in [(&c.typed, &c.using), (&c.using, &c.typed)] {
        let merged = merge_lines(&c.base, ours, theirs, &Labels::default());
        assert!(merged.is_clean());
        let found = check_merge(&[FileVersions {
            path: c.path,
            base: &c.base,
            ours,
            theirs,
            merged: &merged.text,
        }]);
        assert!(found.is_empty(), "{found:#?}");
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_not_reported() {
    let good = adds("new K();");
    // One side makes both changes, the other none, or an unrelated one.
    let both = good.using.replace(VALUE, TYPE);
    for using in [good.base.clone(), format!("{}f();\n", good.base)] {
        assert_silent(&Case {
            typed: good.typed.replace("mid = 1;", "mid = 1; new K();"),
            using,
            ..good.clone()
        });
    }
    // The base already has both.
    assert_silent(&Case {
        base: both.clone(),
        typed: both.replace("return 1", "return 2"),
        using: format!("{both}f(K);\n"),
        ..good.clone()
    });
    // The type-only side still has a use of its own.
    let used = |text: &str| text.replace("return 1;", "return new K();");
    assert_silent(&Case {
        base: used(&good.base),
        typed: used(&good.typed),
        using: format!("{}f(K);\n", used(&good.base)),
        ..good.clone()
    });
    // Both sides make it type-only.
    assert_silent(&Case {
        using: both,
        ..good
    });
}

#[test]
fn a_typeof_the_merge_did_not_break_is_not_reported() {
    let good = adds("f(typeof K);");
    // One side makes both changes, the other none, or an unrelated one.
    for using in [good.base.clone(), format!("{}f();\n", good.base)] {
        assert_silent(&Case {
            typed: good.typed.replace("mid = 1;", "mid = 1; f(typeof K);"),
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
    // The type-only side still has a `typeof K` of its own.
    let used = |text: &str| text.replace("return 1;", "return typeof K;");
    assert_silent(&Case {
        base: used(&good.base),
        typed: used(&good.typed),
        using: format!("{}f(K);\n", used(&good.base)),
        ..good
    });
}

#[test]
fn a_binding_named_type_is_a_value() {
    let value = "import { type } from \"./k\";\n";
    let default = "import type from \"./k\";\n";
    assert_silent(&case("b.ts", value, default, "type.make();"));
    // `type as K` imports a value named `type`.
    let alias = "import { type as K } from \"./k\";\n";
    let more = "import { type as K, J } from \"./k\";\n";
    assert_silent(&case("b.ts", alias, more, "new K();"));
}
