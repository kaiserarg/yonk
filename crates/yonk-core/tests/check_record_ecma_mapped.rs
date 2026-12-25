//! A literal typed `Record<a.E, ..>`, through a namespace import, or
//! `{ [k in E]: .. }` that one side adds and that lacks the enum or union
//! member the other side adds: git merges it clean and it no longer compiles
//! (bead yonk-1lp83.134). `check_record_ecma.rs` covers `Record<E, ..>`.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the literal.
type File<'a> = (&'a str, [&'a str; 3]);

const E: &str = "export enum E {\n  A = 'a',\n  B = 'b',\n}\n";
const E_C: &str = "export enum E {\n  A = 'a',\n  B = 'b',\n  C = 'c',\n}\n";
const K: &str = "export type E = 'a' | 'b';\n";
const K_C: &str = "export type E = 'a' | 'b' | 'c';\n";
const U: &str = "export const u = 0;\n";
const SPACE: &str = "import * as a from './a';\n\
                     export const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2 };\n";
const MAPPED: &str = "import { E } from './a';\n\
                      export const u: { [k in E]: number } = { a: 1, b: 2 };\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// The message, after the side's name, for a literal of type `ty`.
fn enum_message(ty: &str) -> String {
    format!("added `E.C`, but {{}} added a `{ty}` without it")
}

fn union_message(ty: &str) -> String {
    format!("added `\"c\"` to `E`, but {{}} added a `{ty}` without it")
}

/// Git's clean merge of `files`, checked with the member added by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, member, literal])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*member, *literal),
                MergeSide::Theirs => (*literal, *member),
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
    check_merge(&versions)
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

/// Exactly one finding in both side orders, in `path` and with `rest` after the
/// side's name (`{}` is the other side).
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, rest: &str) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{label} {}", rest.replace("{}", other)),
        };
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut found = findings(name, files, side);
        found.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(found, [], "{name}");
    }
}

/// One file: the type, code neither side touches, then the added literal.
fn one_file(before: &str, after: &str, added: &str) -> [String; 3] {
    [
        format!("{before}{PAD}"),
        format!("{after}{PAD}"),
        format!("{before}{PAD}{added}"),
    ]
}

/// `a.ts` with the added member beside `u.ts` with the added literal.
fn assert_enum_silent(name: &str, literal: &str) {
    assert_silent(name, &[("a.ts", [E, E_C, E]), ("u.ts", [U, U, literal])]);
}

fn assert_union_silent(name: &str, literal: &str) {
    assert_silent(name, &[("a.ts", [K, K_C, K]), ("u.ts", [U, U, literal])]);
}

#[test]
fn bead_cases() {
    let files = [("a.ts", [E, E_C, E]), ("u.ts", [U, U, SPACE])];
    let want = "added `E.C`, but {} added a `Record<a.E, number>` without it";
    assert_found("ts-record-namespace", &files, "u.ts", "E", want);

    let files = [("a.ts", [K, K_C, K]), ("u.ts", [U, U, MAPPED])];
    let want = "added `\"c\"` to `E`, but {} added a `{ [k in E]: number }` without it";
    assert_found("ts-mapped-in", &files, "u.ts", "E", want);
}

#[test]
fn reported_for_an_enum() {
    #[rustfmt::skip]
    let table = [
        ("quoted member", "Record<a.E, number>",
            "import * as a from './a';\nconst u: Record<a.E, number> = { [a.E['A']]: 1, [a.E.B]: 2 };\n"),
        ("namespace satisfies", "Record<a.E, number>",
            "import * as a from './a';\nconst u = { [a.E.A]: 1, [a.E.B]: 2 } satisfies Record<a.E, number>;\n"),
        ("namespace class field", "Record<a.E, number>",
            "import * as a from './a';\nclass T {\n  u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2 };\n}\n"),
        ("own type of that name", "Record<a.E, number>",
            "import * as a from './a';\ntype E = 1;\nconst u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2 };\n"),
        ("mapped in a namespace", "{ [k in a.E]: number }",
            "import * as a from './a';\nconst u: { [k in a.E]: number } = { [a.E.A]: 1, [a.E.B]: 2 };\n"),
        ("mapped enum", "{ [k in E]: number }",
            "import { E } from './a';\nconst u: { [k in E]: number } = { [E.A]: 1, [E.B]: 2 };\n"),
    ];
    for (name, ty, literal) in table {
        for path in ["u.ts", "u.tsx"] {
            let files = [("a.ts", [E, E_C, E]), (path, ["", "", literal])];
            assert_found(name, &files, path, "E", &enum_message(ty));
        }
    }
}

#[test]
fn reported_for_a_union() {
    #[rustfmt::skip]
    let table = [
        ("namespace", "Record<a.E, number>",
            "import * as a from './a';\nconst u: Record<a.E, number> = { a: 1, 'b': 2 };\n"),
        ("type namespace", "Record<a.E, number>",
            "import type * as a from './a';\nconst u: Record<a.E, number> = { a: 1, b: 2 };\n"),
        ("mapped in a namespace", "{ [k in a.E]: number }",
            "import * as a from './a';\nconst u: { [k in a.E]: number } = { a: 1, b: 2 };\n"),
        ("readonly", "{ readonly [k in E]: number }",
            "import { E } from './a';\nconst u: { readonly [k in E]: number } = { a: 1, b: 2 };\n"),
        ("satisfies", "{ [k in E]: number }",
            "import { E } from './a';\nconst u = { a: 1, b: 2 } satisfies { [k in E]: number };\n"),
        ("class field", "{ [k in E]: number }",
            "import { E } from './a';\nclass T {\n  u: { [k in E]: number } = { a: 1, b: 2 };\n}\n"),
        ("one per line", "{ [k in E]: number; }",
            "import { E } from './a';\nconst u: {\n  [k in E]: number;\n} = { a: 1, b: 2 };\n"),
        ("own Record type", "{ [k in E]: number }",
            "import { E } from './a';\ntype Record<A> = A[];\nconst u: { [k in E]: number } = { a: 1, b: 2 };\n"),
    ];
    for (name, ty, literal) in table {
        let files = [("a.ts", [K, K_C, K]), ("u.ts", ["", "", literal])];
        assert_found(name, &files, "u.ts", "E", &union_message(ty));
    }
}

#[test]
fn reported_in_one_file() {
    let added = "const u: { [k in E]: number } = { a: 1, b: 2 };\n";
    let versions = one_file(K, K_C, added);
    let file = ("x.ts", versions.each_ref().map(String::as_str));
    let want = union_message("{ [k in E]: number }");
    assert_found("one file", &[file], "x.ts", "E", &want);
}

/// Types that don't need every member, and keys that can't be read.
#[test]
fn not_flagged_by_form() {
    #[rustfmt::skip]
    let table = [
        ("optional", "const u: { [k in E]?: number } = { a: 1, b: 2 };\n"),
        ("plus optional", "const u: { [k in E]+?: number } = { a: 1, b: 2 };\n"),
        ("minus optional", "const u: { [k in E]-?: number } = { a: 1, b: 2 };\n"),
        ("partial", "const u: Partial<{ [k in E]: number }> = { a: 1, b: 2 };\n"),
        ("satisfies optional", "const u = { a: 1, b: 2 } satisfies { [k in E]?: number };\n"),
        ("as", "const u: { [k in E as Exclude<k, 'c'>]: number } = { a: 1, b: 2 };\n"),
        ("spread", "const u: { [k in E]: number } = { ...rest, a: 1, b: 2 };\n"),
        ("computed key", "const u: { [k in E]: number } = { a: 1, b: 2, [key]: 3 };\n"),
        ("keyof", "const u: { [k in keyof E]: number } = { a: 1, b: 2 };\n"),
        ("narrowed", "const u: { [k in Exclude<E, 'c'>]: number } = { a: 1, b: 2 };\n"),
        ("index signature", "const e: E = 'a';\nconst u: { [k: string]: number } = { a: 1, b: 2 };\n"),
        ("union with null", "const u: { [k in E]: number } | null = { a: 1, b: 2 };\n"),
        ("cast", "const u = { a: 1, b: 2 } as { [k in E]: number };\n"),
        ("variable of that name", "const u: { [E in E]: number } = { a: 1, b: 2 };\n"),
        ("type parameter", "function f<E>(e: E) {}\nconst u: { [k in E]: number } = { a: 1, b: 2 };\n"),
    ];
    for (name, literal) in table {
        assert_union_silent(name, &format!("import {{ E }} from './a';\n{literal}"));
    }

    #[rustfmt::skip]
    let table = [
        ("partial", "const u: Partial<Record<a.E, number>> = { [a.E.A]: 1, [a.E.B]: 2 };\n"),
        ("spread", "const u: Record<a.E, number> = { ...rest, [a.E.A]: 1, [a.E.B]: 2 };\n"),
        ("computed key", "const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2, [key]: 3 };\n"),
        ("another object", "const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2, [b.E.C]: 3 };\n"),
        ("bare key", "const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2, [E.C]: 3 };\n"),
        ("deeper type", "const u: Record<a.b.E, number> = { [a.b.E.A]: 1, [a.b.E.B]: 2 };\n"),
        ("deeper key", "const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2, [a.b.E.C]: 3 };\n"),
        ("mapped optional", "const u: { [k in a.E]?: number } = { [a.E.A]: 1, [a.E.B]: 2 };\n"),
        ("own Record type", "type Record<A, B> = Map<A, B>;\nconst u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2 };\n"),
    ];
    for (name, literal) in table {
        assert_enum_silent(name, &format!("import * as a from './a';\n{literal}"));
    }
}

#[test]
fn not_flagged_by_resolution() {
    let tail = "const u: Record<a.E, number> = { [a.E.A]: 1, [a.E.B]: 2 };\n";
    let from = |head: &str| format!("{head}\n{tail}");
    #[rustfmt::skip]
    let table = [
        ("parameter", from("import * as a from './a';\nfunction f(a: number) {}")),
        ("variable", from("import * as a from './a';\nfunction f() {\n  const a = 1;\n}")),
        ("package", from("import * as a from 'a';")),
        ("default import", from("import a from './a';")),
        ("required", from("import a = require('./a');")),
        ("another module", from("import * as a from './z';\nimport * as z from './a';")),
        ("not imported", from("export {};")),
        ("ts-ignore", from("import * as a from './a';\n// @ts-ignore")),
        ("ts-expect-error", from("import * as a from './a';\n// @ts-expect-error")),
        ("ts-nocheck", from("// @ts-nocheck\nimport * as a from './a';")),
        ("mapped ts-ignore", MAPPED.replace("export", "// @ts-ignore\nexport")),
        ("mapped ts-nocheck", format!("// @ts-nocheck\n{MAPPED}")),
    ];
    for (name, literal) in &table {
        match name.starts_with("mapped") {
            true => assert_union_silent(name, literal),
            false => assert_enum_silent(name, literal),
        }
    }

    let a: File = ("a.ts", [E, E_C, E]);
    let u: File = ("u.ts", [U, U, SPACE]);
    assert_silent("two files of that path", &[a, ("a/index.ts", [E; 3]), u]);
    let through = SPACE.replace("./a", "./barrel");
    for barrel in ["export * from './a';\n", "export { E } from './a';\n"] {
        let files = [a, ("barrel.ts", [barrel; 3]), ("u.ts", [U, U, &through])];
        assert_silent(barrel, &files);
    }
    let private = |text: &str| format!("{}export {{}};\n", text.replace("export ", ""));
    let (e, e_c) = (private(E), private(E_C));
    assert_silent("not exported", &[("a.ts", [&e, &e_c, &e]), u]);
}

/// The same code on one side, or broken before the merge.
#[test]
fn one_side_only_or_already_broken() {
    #[rustfmt::skip]
    let table = [
        ("namespace", E, E_C, SPACE, "[a.E.B]: 2", "[a.E.B]: 2, [a.E.C]: 3"),
        ("mapped", K, K_C, MAPPED, "b: 2", "b: 2, c: 3"),
    ];
    for (name, before, after, literal, b, with_c) in table {
        let name = |what: &str| format!("{name}: {what}");
        let member: File = ("a.ts", [before, after, before]);
        // The table is sound: only the changes below make it silent.
        let files = [member, ("u.ts", [U, U, literal])];
        assert_eq!(findings("control", &files, MergeSide::Ours).len(), 1);

        assert_silent(&name("both by one side"), &[member, ("u.ts", [U, literal, U])]);
        assert_silent(&name("literal only"), &[("a.ts", [before; 3]), ("u.ts", [U, U, literal])]);
        assert_silent(&name("member only"), &[member, ("u.ts", [literal; 3])]);

        let lacks_b = literal.replace(b, "");
        assert_ne!(lacks_b, literal);
        assert_silent(&name("added incomplete"), &[member, ("u.ts", [U, U, &lacks_b])]);
        let edited = format!("{lacks_b}{PAD}");
        assert_silent(&name("base lacks one"), &[member, ("u.ts", [&lacks_b, &lacks_b, &edited])]);
        // The member's side left the old literal broken.
        let edited = format!("{literal}{PAD}");
        assert_silent(&name("old literal"), &[member, ("u.ts", [literal, literal, &edited])]);

        // Both sides add the member, and the literal has it.
        let full = literal.replace(b, with_c);
        assert_silent(
            &name("complete"),
            &[("a.ts", [before, after, after]), ("u.ts", [U, U, &full])],
        );
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "[",
        "enum E { A }\nconst u: { [k in]: 1 } = { a: 1 };\n",
        "type E = 'a';\nconst u: { [k in E] } = { a: 1 };\n",
        "type E = 'a' | 'b';\nconst u: { [k in E]: 1 } = { a: 1 };\n",
        "type E = 'a';\nconst u: { [k in E as]: 1 } = {};\nconst v: { [ in E]: 1 } = {};\n",
        "import * as a from './a';\nconst u: Record<a., x> = { [a.E.]: 1 };\n",
        "import * as from './a';\nconst u: Record<.E, x> = { [.E.A]: 1 };\n",
        "import * as a from ;\nconst u: Record<a.E, x> = { [a.E[]]: 1, []: 2 };\n",
        "import * as é from './é';\nconst u: { [é in é.É]: 1 } = { [é.É['é']]: 1 };\n",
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
