//! A literal typed `Readonly<Record<E, ..>>`, `(Record<E, ..>)` or by an alias
//! of a `Record` that one side adds and that lacks the enum or union member the
//! other side adds: git merges it clean and it no longer compiles (bead
//! yonk-1lp83.241). `check_record_ecma.rs` covers a bare `Record<E, ..>` and
//! `check_record_ecma_mapped.rs` a mapped type.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the literal.
type File<'a> = (&'a str, [&'a str; 3]);

const K: &str = "export type E = 'a' | 'b';\n";
const K_C: &str = "export type E = 'a' | 'b' | 'c';\n";
const ENUM: &str = "export enum E {\n  A = 'a',\n  B = 'b',\n}\n";
const ENUM_C: &str = "export enum E {\n  A = 'a',\n  B = 'b',\n  C = 'c',\n}\n";
const U: &str = "export const u = 0;\n";
/// An alias in a file of its own, and a literal typed by it.
const R: &str = "import type { E } from './e.js';\nexport type R = Record<E, string>;\n";
const BY_R: &str =
    "import type { R } from './r.js';\nexport const m: R = { a: 'x', b: 'y' };\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// The message, after the side's name, for a literal of type `ty`.
fn union_message(ty: &str) -> String {
    format!("added `\"c\"` to `E`, but {{}} added a `{ty}` without it")
}

fn enum_message(ty: &str) -> String {
    format!("added `E.C`, but {{}} added a `{ty}` without it")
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

/// Exactly one finding in both side orders, of the kind that makes `yonk check`
/// exit with 2, in `path` and with `rest` after the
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

/// `e.ts` with the added member beside `u.ts` with the added `literal`, below
/// an import of `E`.
fn assert_union(name: &str, literal: &str, ty: Option<&str>) {
    let literal = format!("import type {{ E }} from './e.js';\n{literal}");
    let files = [("e.ts", [K, K_C, K]), ("u.ts", [U, U, &literal])];
    match ty {
        Some(ty) => assert_found(name, &files, "u.ts", "E", &union_message(ty)),
        None => assert_silent(name, &files),
    }
}

/// The same with an alias file `r.ts` that the literal's side adds too.
fn assert_imported(name: &str, alias: &str, literal: &str, ty: Option<&str>) {
    let files = [
        ("e.ts", [K, K_C, K]),
        ("r.ts", ["", "", alias]),
        ("u.ts", [U, U, literal]),
    ];
    match ty {
        Some(ty) => assert_found(name, &files, "u.ts", "E", &union_message(ty)),
        None => assert_silent(name, &files),
    }
}

#[test]
fn bead_cases() {
    #[rustfmt::skip]
    let table = [
        ("ts-record-readonly", "Readonly<Record<E, string>>",
            "export const m: Readonly<Record<E, string>> = { a: 'x', b: 'y' };\n"),
        ("ts-record-paren", "(Record<E, string>)",
            "export const m: (Record<E, string>) = { a: 'x', b: 'y' };\n"),
        ("ts-record-keyed-return", "R",
            "type R = Record<E, string>;\nexport const m: R = { a: 'x', b: 'y' };\n"),
    ];
    for (name, ty, literal) in table {
        assert_union(name, literal, Some(ty));
    }
}

#[test]
fn reported_in_a_wrapper_or_by_a_local_alias() {
    #[rustfmt::skip]
    let table = [
        ("nested", "(Readonly<(Record<E, string>)>)",
            "const m: (Readonly<(Record<E, string>)>) = { a: 'x', b: 'y' };\n"),
        ("satisfies", "Readonly<Record<E, string>>",
            "const m = { a: 'x', b: 'y' } satisfies Readonly<Record<E, string>>;\n"),
        ("satisfies alias", "R",
            "type R = Record<E, string>;\nconst m = { a: 'x', b: 'y' } satisfies R;\n"),
        ("class field", "Readonly<Record<E, string>>",
            "class T {\n  m: Readonly<Record<E, string>> = { a: 'x', b: 'y' };\n}\n"),
        ("mapped", "Readonly<{ [k in E]: string }>",
            "const m: Readonly<{ [k in E]: string }> = { a: 'x', b: 'y' };\n"),
        ("alias in Readonly", "Readonly<R>",
            "type R = Record<E, string>;\nconst m: Readonly<R> = { a: 'x', b: 'y' };\n"),
        ("alias of Readonly", "R",
            "type R = Readonly<Record<E, string>>;\nconst m: R = { a: 'x', b: 'y' };\n"),
        ("alias of parentheses", "R",
            "type R = (Record<E, string>);\nconst m: R = { a: 'x', b: 'y' };\n"),
        ("alias of a mapped type", "R",
            "type R = { [k in E]: string };\nconst m: R = { a: 'x', b: 'y' };\n"),
        ("alias below", "R",
            "const m: R = { a: 'x', b: 'y' };\nexport type R = Record<E, string>;\n"),
        ("own Record beside a mapped type", "R",
            "type Record = 1;\ntype R = { [k in E]: string };\nconst m: R = { a: 'x', b: 'y' };\n"),
    ];
    for (name, ty, literal) in table {
        assert_union(name, literal, Some(ty));
    }
}

#[test]
fn reported_by_an_imported_alias() {
    let m = |import: &str, ty: &str| {
        format!("{import}\nexport const m: {ty} = {{ a: 'x', b: 'y' }};\n")
    };
    #[rustfmt::skip]
    let table = [
        ("by name", R.to_string(), BY_R.to_string(), "R"),
        ("renamed", R.to_string(), m("import { type R as Q } from './r';", "Q"), "Q"),
        ("in Readonly", R.to_string(), m("import type { R } from './r';", "Readonly<R>"), "Readonly<R>"),
        ("renamed key", R.replace("{ E }", "{ E as F }").replace("<E", "<F"), BY_R.to_string(), "R"),
        ("key in a namespace", R.replace("{ E }", "* as e").replace("<E", "<e.E"), BY_R.to_string(), "R"),
        ("mapped", R.replace("Record<E, string>", "{ [k in E]: string }"), BY_R.to_string(), "R"),
        // Each file has its own scope.
        ("own Record beside the literal", R.to_string(), format!("{BY_R}type Record = 1;\n"), "R"),
        ("own E beside the literal", R.to_string(), format!("{BY_R}type E = 1;\n"), "R"),
    ];
    for (name, alias, literal, ty) in &table {
        assert_imported(name, alias, literal, Some(ty));
    }

    let alias = "export type R = Record<E, string>;\n";
    let [k, k_c] = [K, K_C].map(|k| format!("{k}{PAD}{alias}"));
    let literal = BY_R.replace("./r.js", "./e.js");
    let files = [("e.ts", [&*k, &*k_c, &*k]), ("u.ts", [U, U, &literal])];
    assert_found("beside the union", &files, "u.ts", "E", &union_message("R"));
}

#[test]
fn reported_for_an_enum() {
    let alias = R.replace("import type", "import");
    #[rustfmt::skip]
    let table = [
        ("Readonly", "Readonly<Record<E, string>>",
            "import { E } from './e';\nconst m: Readonly<Record<E, string>> = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("local alias", "R",
            "import { E } from './e';\ntype R = Record<E, string>;\nconst m: R = { [E.A]: 'x', [E['B']]: 'y' };\n"),
        ("imported alias", "R",
            "import { E } from './e';\nimport { R } from './r';\nconst m: R = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("keys spelled another way", "R",
            "import * as e from './e';\nimport { R } from './r';\nconst m: R = { [e.E.A]: 'x', [e.E.B]: 'y' };\n"),
    ];
    for (name, ty, literal) in table {
        let files = [
            ("e.ts", [ENUM, ENUM_C, ENUM]),
            ("r.ts", ["", "", &*alias]),
            ("u.ts", [U, U, literal]),
        ];
        assert_found(name, &files, "u.ts", "E", &enum_message(ty));
    }
}

/// Types that don't need every member or can't be read, and literals that may
/// have it.
#[test]
fn not_flagged_by_form() {
    let m = |ty: &str| format!("const m: {ty} = {{ a: 'x', b: 'y' }};\n");
    let by_r = |head: &str| format!("{head}\n{}", m("R"));
    let alias = "type R = Record<E, string>;";
    #[rustfmt::skip]
    let table = [
        ("Partial", m("Partial<Record<E, string>>")),
        ("Partial in Readonly", m("Readonly<Partial<Record<E, string>>>")),
        ("Readonly in Partial", m("Partial<Readonly<Record<E, string>>>")),
        ("Partial in parentheses", m("(Partial<Record<E, string>>)")),
        ("Required", m("Required<Record<E, string>>")),
        ("Omit", m("Omit<Record<E, string>, 'c'>")),
        ("union", m("(Record<E, string> | null)")),
        ("array", m("Readonly<Record<E, string>[]>")),
        ("optional mapped", m("Readonly<{ [k in E]?: string }>")),
        ("alias of Partial", by_r("type R = Partial<Record<E, string>>;")),
        ("alias in Partial", format!("{alias}\n{}", m("Partial<R>"))),
        ("alias of an optional mapped type", by_r("type R = { [k in E]?: string };")),
        ("alias of a union", by_r("type R = Record<E, string> | Record<string, string>;")),
        ("generic alias", by_r("type R<T = string> = Record<E, T>;")),
        ("generic alias with arguments", format!("type R<T> = Record<E, T>;\n{}", m("R<string>"))),
        ("generic key", format!("type R<E> = Record<E & string, 1>;\n{}", m("R<'a'>"))),
        ("alias of an alias", by_r("type Q = Record<E, string>;\ntype R = Q;")),
        ("alias twice", by_r("type R = Record<E, string>;\ntype R = Record<E, string>;")),
        ("alias and interface", by_r("type R = Record<E, string>;\ninterface R { a: string }")),
        ("type parameter of the alias's name", by_r("type R = Record<E, string>;\nfunction f<R>(r: R) {}")),
        ("alias in a function", by_r("function f() {\n  type R = Record<E, string>;\n}")),
        ("alias in a namespace", by_r("namespace N {\n  export type R = Record<E, string>;\n}")),
        ("own Record", format!("type Record<A, B> = Map<A, B>;\n{}", m("Readonly<Record<E, string>>"))),
        ("own Record for an alias", by_r("type Record<A, B> = Map<A, B>;\ntype R = Record<E, string>;")),
        ("imported Record", by_r("import { Record } from './x';\ntype R = Record<E, string>;")),
        ("own Readonly", format!("type Readonly<T> = Partial<T>;\n{}", m("Readonly<Record<E, string>>"))),
        ("own Readonly for an alias", by_r("type Readonly<T> = Partial<T>;\ntype R = Readonly<Record<E, string>>;")),
        ("own Readonly around an alias", format!("type Readonly<T> = Partial<T>;\n{alias}\n{}", m("Readonly<R>"))),
        ("spread", "const m: Readonly<Record<E, string>> = { ...rest, a: 'x', b: 'y' };\n".into()),
        ("spread by alias", format!("{alias}\nconst m: R = {{ ...rest, a: 'x', b: 'y' }};\n")),
        ("computed key", "const m: (Record<E, string>) = { a: 'x', b: 'y', [key]: 'z' };\n".into()),
        ("computed key by alias", format!("{alias}\nconst m: R = {{ a: 'x', b: 'y', [key]: 'z' }};\n")),
        ("computed member by alias", format!("{alias}\nconst m: R = {{ a: 'x', b: 'y', [o.key]: 'z' }};\n")),
        ("cast", format!("{alias}\nconst m = {{ a: 'x', b: 'y' }} as R;\n")),
        ("ts-ignore", format!("{alias}\n// @ts-ignore\n{}", m("R"))),
        ("ts-expect-error", format!("// @ts-expect-error\n{}", m("Readonly<Record<E, string>>"))),
        ("ts-nocheck", format!("// @ts-nocheck\n{alias}\n{}", m("R"))),
    ];
    for (name, literal) in &table {
        assert_union(name, literal, None);
    }
}

#[test]
fn not_flagged_by_an_imported_alias() {
    let alias = |ty: &str| format!("import type {{ E }} from './e';\nexport type R = {ty};\n");
    #[rustfmt::skip]
    let table = [
        ("Partial", alias("Partial<Record<E, string>>")),
        ("generic", R.replace("type R", "type R<T = 1>")),
        ("twice", format!("{R}export type R = Record<E, string>;\n")),
        ("not exported", R.replace("export ", "")),
        ("own Record", format!("{R}type Record<A, B> = Map<A, B>;\n")),
        ("own Readonly", format!("{}type Readonly<T> = T;\n", alias("Readonly<Record<E, string>>"))),
        ("shadowed key", format!("{R}function f<E>(e: E) {{}}\n")),
        ("another E", "type E = 'a' | 'b';\nexport type R = Record<E, string>;\n".into()),
        ("E of a package", R.replace("./e.js", "e")),
    ];
    for (name, alias) in &table {
        assert_imported(name, alias, BY_R, None);
    }

    #[rustfmt::skip]
    let table = [
        ("package", BY_R.replace("./r.js", "r")),
        ("default import", BY_R.replace("{ R }", "R")),
        ("namespace import", BY_R.replace("{ R }", "* as r").replace(": R", ": r.R")),
        ("another file", BY_R.replace("./r.js", "./z.js")),
        ("not imported", BY_R.replace("{ R }", "{ Q }")),
        ("shadowed", format!("{BY_R}function f<R>(r: R) {{}}\n")),
        ("own Readonly", format!("{}type Readonly<T> = Partial<T>;\n", BY_R.replace(": R", ": Readonly<R>"))),
        ("spread", BY_R.replace("{ a:", "{ ...rest, a:")),
        ("ts-ignore", BY_R.replace("export", "// @ts-ignore\nexport")),
        ("ts-nocheck", format!("// @ts-nocheck\n{BY_R}")),
    ];
    for (name, literal) in &table {
        assert_imported(name, R, literal, None);
    }

    let e: File = ("e.ts", [K, K_C, K]);
    let r: File = ("r.ts", ["", "", R]);
    let twin: File = ("r/index.ts", ["", "", "export type R = 1;\n"]);
    // `./r.js` can name only `r.ts`.
    let either = BY_R.replace("./r.js", "./r");
    let by_r: File = ("u.ts", [U, U, &either]);
    assert_silent("two files of that path", &[e, r, twin, by_r]);
    let through = BY_R.replace("./r.js", "./barrel.js");
    for barrel in ["export * from './r';\n", "export type { R } from './r';\n"] {
        let barrel_file = ("barrel.ts", ["", "", barrel]);
        assert_silent(barrel, &[e, r, barrel_file, ("u.ts", [U, U, &through])]);
    }
}

/// `[E.A]` keys behind an alias must be of the alias's enum.
#[test]
fn not_flagged_for_keys_of_another_enum() {
    #[rustfmt::skip]
    let table = [
        ("another file's", "import { E } from './f';\nimport { R } from './r';\nconst m: R = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("its own", "import { R } from './r';\nenum E { A = 'a', B = 'b' }\nconst m: R = { [E.A]: 'x', [E.B]: 'y' };\n"),
        ("two", "import { E } from './e';\nimport { E as F } from './f';\nimport { R } from './r';\nconst m: R = { [E.A]: 'x', [F.B]: 'y' };\n"),
        ("deeper", "import * as a from './e';\nimport { R } from './r';\nconst m: R = { [a.b.E.A]: 'x', [a.b.E.B]: 'y' };\n"),
    ];
    let alias = R.replace("import type", "import");
    for (name, literal) in table {
        let files = [
            ("e.ts", [ENUM, ENUM_C, ENUM]),
            ("f.ts", ["", "", ENUM]),
            ("r.ts", ["", "", &*alias]),
            ("u.ts", [U, U, literal]),
        ];
        assert_silent(name, &files);
    }
}

/// The same code on one side, or broken before the merge.
#[test]
fn one_side_only_or_already_broken() {
    let import = "import type { E } from './e.js';\n";
    let readonly = "export const m: Readonly<Record<E, string>> = { a: 'x', b: 'y' };\n";
    let local = "type R = Record<E, string>;\nexport const m: R = { a: 'x', b: 'y' };\n";
    let table = [
        ("Readonly", format!("{import}{readonly}")),
        ("local alias", format!("{import}{local}")),
        ("imported alias", BY_R.to_string()),
    ];
    let member: File = ("e.ts", [K, K_C, K]);
    let r: File = ("r.ts", [R; 3]);
    for (name, literal) in &table {
        let name = |what: &str| format!("{name}: {what}");
        let silent = |what: &str, e: File, u: [&str; 3]| {
            assert_silent(&name(what), &[e, r, ("u.ts", u)]);
        };
        // The table is sound: only the changes below make it silent.
        let files = [member, r, ("u.ts", [U, U, literal])];
        assert_eq!(findings("control", &files, MergeSide::Ours).len(), 1);

        silent("both by one side", member, [U, literal, U]);
        silent("literal only", ("e.ts", [K; 3]), [U, U, literal]);
        silent("member only", member, [literal; 3]);

        let lacks_b = literal.replace(", b: 'y'", "");
        assert_ne!(&lacks_b, literal);
        silent("added incomplete", member, [U, U, &lacks_b]);
        let edited = format!("{lacks_b}{PAD}");
        silent("base lacks one", member, [&lacks_b, &lacks_b, &edited]);
        // The member's side left the old literal broken.
        let edited = format!("{literal}{PAD}");
        silent("old literal", member, [literal, literal, &edited]);

        // Both sides add the member, and the literal has it.
        let full = literal.replace("b: 'y'", "b: 'y', c: 'z'");
        silent("complete", ("e.ts", [K, K_C, K_C]), [U, U, &full]);
    }
}

/// The member's side alone broke an old literal; the other side only made its
/// alias readable.
#[test]
fn not_flagged_for_an_old_literal_with_a_new_alias() {
    let chained = "import type { E } from './e.js';\ntype Q = Record<E, string>;\n\
                   export type R = Q;\n";
    let edited = format!("{BY_R}{PAD}");
    let files = [
        ("e.ts", [K, K_C, K]),
        ("r.ts", [chained, chained, R]),
        ("u.ts", [BY_R, BY_R, &edited]),
    ];
    assert_silent("alias in another file", &files);

    let literal = "export const m: R = { a: 'x', b: 'y' };\n";
    let [before, after] = [chained, R].map(|alias| format!("{alias}{PAD}{literal}"));
    let files = [("e.ts", [K, K_C, K]), ("u.ts", [&before, &before, &after])];
    assert_silent("alias in the same file", &files);
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type E = 'a';\nconst m: Readonly<> = { a: 1 };\n",
        "type E = 'a';\nconst m: Readonly<Record<E, 1>, E> = { a: 1 };\n",
        "type E = 'a';\nconst m: () = { a: 1 };\nconst n: (Record<E, 1> = {};\n",
        "type E = 'a' | 'b';\nconst m: (Readonly<Record<E, 1>>) = { a: 1 };\n",
        "type E = 'a' | 'b';\ntype R = Record<E, 1>;\nconst m: R = { a: 1, [E.]: 2, [.A]: 3 };\n",
        "type R = R;\nconst m: R = { a: 1 };\n",
        "type R = ;\nconst m: R = { a: 1 };\n",
        "type R = Q;\ntype Q = R;\nconst m: Readonly<R> = { a: 1 };\n",
        "type É = 'é';\ntype Ř = Record<É, 1>;\nconst m: Ř = { é: 1, ['é']: 2, [É.é]: 3 };\n",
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
