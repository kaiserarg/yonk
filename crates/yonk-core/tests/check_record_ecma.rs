//! A `Record<E, ..>` literal one side adds that lacks the enum or union member
//! the other side adds: git merges it clean and it no longer compiles (bead
//! yonk-4bbnl).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the literal.
type File<'a> = (&'a str, [&'a str; 3]);

const E: &str = "export enum E {\n  A = \"a\",\n  B = \"b\",\n}\n";
const E_C: &str = "export enum E {\n  A = \"a\",\n  B = \"b\",\n  C = \"c\",\n}\n";
const K: &str = "export type K = \"a\" | \"b\";\n";
const K_C: &str = "export type K = \"a\" | \"b\" | \"c\";\n";
const L: &str = "import { E } from \"./e\";\n\nexport const L: Record<E, string> = {\n  \
                 [E.A]: \"x\",\n  [E.B]: \"y\",\n};\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

const ENUM: &str = "added `E.C`, but {} added a `Record<E, string>` without it";
const UNION: &str = "added `\"c\"` to `K`, but {} added a `Record<K, string>` without it";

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

#[test]
fn bead_case() {
    let files = [("e.ts", [E, E_C, E]), ("b.ts", ["", "", L])];
    assert_found("bead", &files, "b.ts", "E", ENUM);
}

#[test]
fn check_of_one_file() {
    let added = "const L: Record<E, string> = { [E.A]: \"x\", [E.B]: \"y\" };\n";
    let [base, ours, theirs] = one_file(E, E_C, added);
    let merged = format!("{E_C}{PAD}{added}");
    let found = check(Language::TypeScript, &base, &ours, &theirs, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, None);
    assert_eq!(found[0].message, format!("ours {}", ENUM.replace("{}", "theirs")));
}

#[test]
fn reported_in_one_file() {
    let implicit = "enum E {\n  A,\n  B,\n}\n";
    let implicit_c = "enum E {\n  A,\n  B,\n  C,\n}\n";
    #[rustfmt::skip]
    let table = [
        ("annotated", E, E_C, "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("quoted member", E, E_C, "const L: Record<E, string> = { [E['A']]: 'x', [E.B]: 'y' };\n"),
        ("satisfies", E, E_C, "const L = { [E.A]: 'x', [E.B]: 'y' } satisfies Record<E, string>;\n"),
        ("as const satisfies", E, E_C,
            "const L = { [E.A]: 'x', [E.B]: 'y' } as const satisfies Record<E, string>;\n"),
        ("default export", E, E_C,
            "export default { [E.A]: 'x', [E.B]: 'y' } satisfies Record<E, string>;\n"),
        ("wrapped type", E, E_C, "const L: Record<\n  E, string\n> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("class field", E, E_C, "class T {\n  l: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n}\n"),
        ("in a function", E, E_C,
            "function f() {\n  const l: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n  return l;\n}\n"),
        ("implicit values", implicit, implicit_c, "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("implicit after explicit", "enum E {\n  A,\n  B = 4,\n}\n", "enum E {\n  A,\n  B = 4,\n  C,\n}\n",
            "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("explicit to implicit", "enum E {\n  A = 0,\n  B = 1,\n}\n", "enum E {\n  A = 0,\n  B = 1,\n  C,\n}\n",
            "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("other comment", E, E_C, "// Labels.\nconst L: Record<E, string> = { [E.A]: 'x', /* b */ [E.B]: 'y' };\n"),
    ];
    for (name, before, after, added) in table {
        let versions = one_file(before, after, added);
        for path in ["x.ts", "x.tsx"] {
            let file = (path, versions.each_ref().map(String::as_str));
            let want = match name {
                "wrapped type" => ENUM.replace("<E, string>", "< E, string >"),
                _ => ENUM.to_string(),
            };
            assert_found(name, &[file], path, "E", &want);
        }
    }

    #[rustfmt::skip]
    let table = [
        ("union", K, K_C, "const L: Record<K, string> = { a: 'x', 'b': 'y' };\n"),
        ("union satisfies", K, K_C, "const L = { a: 'x', ['b']: 'y' } satisfies Record<K, string>;\n"),
        ("shorthand", K, K_C, "const L: Record<K, string> = { a, b };\n"),
        ("method", K, K_C, "const L: Record<K, string> = { a() {}, b: f };\n"),
        ("one per line", "type K =\n  | 'a'\n  | 'b';\n", "type K =\n  | 'a'\n  | 'b'\n  | 'c';\n",
            "const L: Record<K, string> = { a: 'x', b: 'y' };\n"),
    ];
    for (name, before, after, added) in table {
        let versions = one_file(before, after, added);
        let file = ("x.ts", versions.each_ref().map(String::as_str));
        assert_found(name, &[file], "x.ts", "K", UNION);
    }
}

#[test]
fn reported_across_files() {
    let union = "import type { K } from './e';\nconst L: Record<K, string> = { a: 'x', b: 'y' };\n";
    let files = [("src/e.ts", [K, K_C, K]), ("src/b.ts", ["", "", union])];
    assert_found("imported union", &files, "src/b.ts", "K", UNION);

    let alias = "import { E as F } from '../e';\nconst L: Record<F, string> = { [F.A]: 'x', [F.B]: 'y' };\n";
    let files = [("src/e.ts", [E, E_C, E]), ("src/b/b.tsx", ["", "", alias])];
    let want = ENUM.replace("Record<E", "Record<F");
    assert_found("alias", &files, "src/b/b.tsx", "E", &want);

    let old = "import { E } from './e';\n\nexport const f = (e: E) => e;\n";
    let new = format!("{old}\nexport const L: Record<E, string> = {{ [E.A]: 'x', [E.B]: 'y' }};\n");
    let files = [("e.ts", [E, E_C, E]), ("b.ts", [old, old, &new])];
    assert_found("into an old file", &files, "b.ts", "E", ENUM);
}

#[test]
fn two_members_are_one_finding() {
    let after = E_C.replace("  C = \"c\",\n", "  C = \"c\",\n  D = \"d\",\n");
    let files = [("e.ts", [E, &after, E]), ("b.ts", ["", "", L])];
    let want = "added `E.C`, `E.D`, but {} added a `Record<E, string>` without them";
    assert_found("two", &files, "b.ts", "E", want);
}

#[test]
fn not_flagged_in_one_file() {
    let ok = "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n";
    let after = |tail: &str| format!("{ok}{tail}\n");
    let generic = after("function g<E>(e: E) {}");
    let mapped = after("type M = { [E in 'q']: 1 };");
    let parameter = after("function g(E: number) {}");
    let destructured = after("const { q: [E] } = z;");
    let record_type = after("type Record<A, B> = Map<A, B>;");
    let record_interface = after("interface Record<A, B> { a: A; b: B }");
    let record_import = after("import { Record } from 'immutable';");
    let namespace_twin = after("namespace E { export const z = 1; }");
    #[rustfmt::skip]
    let table: &[(&str, &str, &str, &str)] = &[
        ("partial", E, E_C, "const L: Partial<Record<E, string>> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("satisfies partial", E, E_C, "const L = { [E.A]: 'x' } satisfies Partial<Record<E, string>>;\n"),
        ("spread", E, E_C, "const L: Record<E, string> = { ...rest, [E.A]: 'x', [E.B]: 'y' };\n"),
        ("satisfies spread", E, E_C, "const L = { ...rest, [E.A]: 'x', [E.B]: 'y' } satisfies Record<E, string>;\n"),
        ("has the member's value", E, "export enum E {\n  A = \"a\",\n  B = \"b\",\n  C = \"a\",\n}\n", ok),
        ("unknown key", E, E_C, "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y', [key]: 'z' };\n"),
        ("another object's key", E, E_C, "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y', [F.C]: 'z' };\n"),
        ("string key for an enum", E, E_C, "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y', c: 'z' };\n"),
        ("union type", E, E_C, "const L: Record<E, string> | null = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("cast", E, E_C, "const L = { [E.A]: 'x', [E.B]: 'y' } as Record<E, string>;\n"),
        ("union key", E, E_C, "const L: Record<E | 'z', string> = { [E.A]: 'x', [E.B]: 'y', z: '' };\n"),
        ("excluded key", E, E_C, "const L: Record<Exclude<E, E.C>, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("type parameter", E, E_C, &generic),
        ("mapped type", E, E_C, &mapped),
        ("parameter", E, E_C, &parameter),
        ("destructured", E, E_C, &destructured),
        ("own Record type", E, E_C, &record_type),
        ("own Record interface", E, E_C, &record_interface),
        ("imported Record", E, E_C, &record_import),
        ("merged namespace", E, E_C, &namespace_twin),
        ("in a namespace", E, E_C, "namespace N {\n  const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n}\n"),
        ("ts-ignore", E, E_C, "// @ts-ignore\nconst L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("ts-expect-error", E, E_C,
            "class T {\n  // @ts-expect-error later\n  l: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n}\n"),
        ("ts-nocheck", E, E_C, "// @ts-nocheck\nconst L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("computed value", E, "export enum E {\n  A = \"a\",\n  B = \"b\",\n  C = f(),\n}\n", ok),
        ("template type", "type K = 'a';\n", "type K = 'a' | `c${string}`;\n", "const L: Record<K, string> = { a: 'x' };\n"),
        ("wider union", "type K = 'a';\n", "type K = 'a' | string;\n", "const L: Record<K, string> = { a: 'x' };\n"),
        ("generic alias", "type K<T> = 'a';\n", "type K<T> = 'a' | 'c';\n", "const L: Record<K, string> = { a: 'x' };\n"),
        ("union spread", K, K_C, "const L: Record<K, string> = { a: 'x', ...b };\n"),
        ("union partial", K, K_C, "const L: Partial<Record<K, string>> = { a: 'x' };\n"),
        ("member renamed", E, "export enum E {\n  A = \"a\",\n  C = \"b\",\n}\n", ok),
    ];
    for (name, before, after, added) in table {
        let versions = one_file(before, after, added);
        assert_silent(name, &[("x.ts", versions.each_ref().map(String::as_str))]);
    }
}

#[test]
fn not_flagged_across_files() {
    let tail = "const L: Record<E, string> = { [E.A]: 'x', [E.B]: 'y' };\n";
    let own = format!("{E}{tail}");
    let from = |import: &str| format!("{import}\n{tail}");
    let other = from("import { E } from './other';");
    let package = from("import { E } from 'e';");
    let default = from("import E from './e';");
    let namespace = "import * as e from './e';\nconst L: Record<e.E, string> = { [e.E.A]: 'x', [e.E.B]: 'y' };\n";
    let global = format!("export {{}};\n{tail}");
    let enum_file: File = ("e.ts", [E, E_C, E]);
    for (name, text) in [
        ("own enum of that name", own.as_str()),
        ("package", &package),
        ("default import", &default),
        ("namespace import", namespace),
        ("not imported", &global),
    ] {
        assert_silent(name, &[enum_file, ("b.ts", ["", "", text])]);
    }
    assert_silent(
        "imported from another file",
        &[enum_file, ("other.ts", ["", "", E]), ("b.ts", ["", "", &other])],
    );
    let barrel = "export { E } from './e';\n";
    assert_silent(
        "re-export",
        &[enum_file, ("other.ts", [barrel; 3]), ("b.ts", ["", "", &other])],
    );
    assert_silent(
        "two files of that path",
        &[enum_file, ("e/index.ts", [E; 3]), ("b.ts", ["", "", L])],
    );
    let augment = "import './e';\ndeclare module './e' {\n  interface X { e: E }\n}\n";
    assert_silent(
        "declare module",
        &[enum_file, ("d.ts", [augment; 3]), ("b.ts", ["", "", L])],
    );
    let private = E.replace("export ", "");
    let private_c = E_C.replace("export ", "");
    assert_silent(
        "not exported",
        &[("e.ts", [&private, &private_c, &private]), ("b.ts", ["", "", L])],
    );
    // Scripts share one global scope, where enums merge.
    let script = one_file(&private, &private_c, tail);
    assert_silent(
        "two scripts",
        &[
            ("x.ts", script.each_ref().map(String::as_str)),
            ("y.ts", ["enum E {\n  Z = 'z',\n}\n"; 3]),
        ],
    );
}

#[test]
fn one_side_only() {
    // The side that adds the member adds the incomplete literal too.
    let files = [("e.ts", [E, E_C, E]), ("b.ts", ["", L, ""])];
    assert_silent("both by one side", &files);
    // Nobody adds a member.
    assert_silent("literal only", &[("e.ts", [E; 3]), ("b.ts", ["", "", L])]);
    assert_silent("member only", &[("e.ts", [E, E_C, E]), ("b.ts", [L; 3])]);
}

#[test]
fn already_broken() {
    let lacks_b = L.replace("  [E.B]: \"y\",\n", "");
    let edited = format!("{lacks_b}{PAD}");
    let e = ("e.ts", [E, E_C, E]);
    assert_silent("base lacks one", &[e, ("b.ts", [&lacks_b, &lacks_b, &edited])]);
    assert_silent("added incomplete", &[e, ("b.ts", ["", "", &lacks_b])]);
    // The member's side left the old literal broken.
    let edited = format!("{L}{PAD}");
    assert_silent("old literal", &[e, ("b.ts", [L, L, &edited])]);
}

#[test]
fn complete_literal() {
    // Both sides add a member; the literal has the one of its own side.
    let e_d = E.replace("export enum E {\n", "export enum E {\n  D = \"d\",\n");
    let full = L.replace("  [E.A]", "  [E.D]: \"d\",\n  [E.A]");
    assert_found(
        "own member",
        &[("e.ts", [E, E_C, &e_d]), ("b.ts", ["", "", &full])],
        "b.ts",
        "E",
        ENUM,
    );
    // Both add C: the literal has it.
    let all = L.replace("  [E.A]", "  [E.C]: \"c\",\n  [E.A]");
    assert_silent("same member", &[("e.ts", [E, E_C, E_C]), ("b.ts", ["", "", &all])]);
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "enum E {}\nconst L: Record<E, string> = {};\n",
        "enum E { A }\nconst L: Record<> = {};\nconst M: Record<E> = {};\n",
        "enum E { A = 9223372036854775807, B }\nconst L: Record<E, string> = { [E.A]: '' };\n",
        "enum E { A = 9007199254740991, B }\nconst L: Record<E, string> = { [E.A]: '' };\n",
        "enum E { A, B\nconst L: Record<E, string = { [E.A: '' ;\n",
        "enum E { 'é' = 'é' }\nconst L = { [E['é']]: '' } satisfies Record<E, string>;\n",
        "type K = | 'a';\nconst L: Record<K, string> = { [K.]: 1, [``]: 2, 1: 3 };\n",
        "type K = '';\nconst L: Record<K, string> = { '': 1 };\n",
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
