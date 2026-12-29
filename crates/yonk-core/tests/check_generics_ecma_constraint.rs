//! A type parameter of a TypeScript type or function that one side gives a
//! primitive constraint, and a use that doesn't fit it that the other side
//! adds: git merges it clean and it no longer compiles (bead
//! yonk-1lp83.396).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that changes the constraint,
/// and that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const K: &str = "export interface K<T> {\n  a: T;\n}\n";
const K_S: &str = "export interface K<T extends string> {\n  a: T;\n}\n";
const F: &str = "export function f<T>(x: T): T {\n  return x;\n}\n";
const F_S: &str = "export function f<T extends string>(x: T): T {\n  return x;\n}\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";
const IMPORT: &str = "import { K, f } from './a';";

/// Git's clean merge of `files`, checked with the constraint changed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, changes, uses])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*changes, *uses),
                MergeSide::Theirs => (*uses, *changes),
            };
            let merged = merge_lines(base, ours, theirs, &Labels::default());
            assert!(merged.is_clean(), "{name}: conflicts\n{}", merged.text);
            // Without this a silent case could pass by accident.
            let lang = Language::from_path(std::path::Path::new(path)).unwrap();
            for text in [*base, ours, theirs, &merged.text] {
                assert!(parse_entities(lang, text).is_ok(), "{name}\n{text}");
            }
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

/// Exactly one finding of any kind in both side orders, in `path` and with
/// `rest` after the side's name (`{}` is the other side).
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, rest: &str) {
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{label} {}", rest.replace("{}", other)),
        };
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(name, files, side), [], "{name}");
    }
}

/// `u.ts` with `import` as line 1 and `code` from line 3.
fn user(import: &str, code: &str) -> String {
    format!("{import}\n\n{code}\n")
}

/// `a.ts` changed from `base` to `changed`, and a new `u.ts` with `code` on
/// line 3: one finding for `symbol`, whose constraint is now `now`, which ends
/// in `added` and the line.
fn found([base, changed]: [&str; 2], import: &str, code: &str, [symbol, now, added]: [&str; 3]) {
    let u = user(import, code);
    let files = [("a.ts", [base, changed, base]), ("u.ts", ["", "", &u])];
    let want = format!("made `T` of `{symbol}` extend `{now}`, but {{}} added {added} at line 3");
    assert_found(&format!("{changed}{code}"), &files, "u.ts", symbol, &want);
}

fn silent([base, changed]: [&str; 2], code: &str) {
    let u = user(IMPORT, code);
    let files = [("a.ts", [base, changed, base]), ("u.ts", ["", "", &u])];
    assert_silent(&format!("{changed}{code}"), &files);
}

/// `f` with these type parameters and parameters.
fn func(types: &str, params: &str) -> String {
    format!("export function f<{types}>({params}): void {{}}\n")
}

#[test]
fn bead_cases() {
    let b = "import type { K } from './a';\n\nexport const z = 1;\n";
    let u = format!("{b}export let k: K<number> | undefined;\n");
    let files = [("a.ts", [K, K_S, K]), ("b.ts", [b, b, &u])];
    let want = "made `T` of `K` extend `string`, but {} added a use with `number` at line 4";
    assert_found("constraint-type", &files, "b.ts", "K", want);

    let b = "import { f } from './a';\n\nexport const z = 1;\n";
    let base = "export function f<T>(x?: T): void {}\n";
    let changed = "export function f<T extends string>(x?: T): void {}\n";
    let u = format!("{b}f<number>();\n");
    let files = [("a.ts", [base, changed, base]), ("b.ts", [b, b, &u])];
    let want = "made `T` of `f` extend `string`, but {} added a use with `number` at line 4";
    assert_found("constraint-explicit", &files, "b.ts", "f", want);

    let u = format!("{b}export const y = f(1);\n");
    let files = [("a.ts", [F, F_S, F]), ("b.ts", [b, b, &u])];
    let want = "made `T` of `f` extend `string`, but {} added a use with `1` at line 4";
    assert_found("constraint-call", &files, "b.ts", "f", want);
}

#[test]
fn every_declaration_and_import_is_reported() {
    let number = ["K", "string", "a use with `number`"];
    let class = [K, K_S].map(|k| k.replace("interface", "class"));
    let class = [class[0].as_str(), &class[1]];
    found(class, IMPORT, "export class D extends K<number> {}", number);
    found(class, IMPORT, "export let k: K<number>;", number);
    let alias = ["export type K<T> = T[];\n", "export type K<T extends string> = T[];\n"];
    found(alias, IMPORT, "export let k: K<number>;", number);

    let space = "import * as a from './a';";
    found([K, K_S], space, "export let k: a.K<number>;", number);
    let one = ["f", "string", "a use with `1`"];
    found([F, F_S], space, "a.f(1);", one);
    found([F, F_S], "import { f as g } from './a';", "g(1);", one);
    let asynced = [F, F_S].map(|f| f.replace("function", "async function"));
    found([&asynced[0], &asynced[1]], IMPORT, "f(1);", one);

    let [base, changed] = [F, F_S].map(|f| format!("{f}{PAD}"));
    let uses = format!("{base}f(1);\n");
    let want = "made `T` of `f` extend `string`, but {} added a use with `1` at line 10";
    let files = [("a.ts", [base.as_str(), &changed, &uses])];
    assert_found("same file", &files, "a.ts", "f", want);
}

#[test]
fn every_known_type_is_reported() {
    let k = |list: &str| K.replace("<T>", &format!("<{list}>"));
    let number = "a use with `number`";
    for (old, new, now, arg, added) in [
        ("T extends string | number", "T extends string", "string", "number", number),
        ("T", "T extends string | null", "string | null", "number", number),
        ("T", "T extends\n  | string\n  | boolean", "| string | boolean", "number", number),
        ("T", "T extends number", "number", "'a'", "a use with `'a'`"),
        ("T", "T extends number", "number", "true", "a use with `true`"),
        ("T", "T extends string", "string", "-1", "a use with `-1`"),
        ("T", "T extends string", "string", "string | 1", "a use with `string | 1`"),
        ("T", "T extends symbol", "symbol", "(string)", "a use with `(string)`"),
        ("U, T", "U, T extends string", "string", "any, number", number),
    ] {
        let code = format!("export let k: K<{arg}>;");
        found([&k(old), &k(new)], IMPORT, &code, ["K", now, added]);
    }
    // No long text in the message.
    let long = format!("export let k: K<'{}'>;", "a".repeat(60));
    let added = "a use that doesn't fit";
    found([K, &k("T extends number")], IMPORT, &long, ["K", "number", added]);
}

#[test]
fn every_literal_is_reported() {
    let base = func("T", "x: T, y?: T");
    for (new, args) in [
        ("string", "1"),
        ("string", "-1"),
        ("string", "(1)"),
        ("string", "true"),
        ("number", "'a'"),
        ("string", "1, 2"),
    ] {
        let changed = func(&format!("T extends {new}"), "x: T, y?: T");
        let quoted = args.split(',').next().unwrap();
        let added = format!("a use with `{quoted}`");
        let code = format!("f({args});");
        found([&base, &changed], IMPORT, &code, ["f", new, &added]);
    }
    let changed = func("T extends number", "x: T, y?: T");
    let want = ["f", "number", "a use that doesn't fit"];
    found([&base, &changed], IMPORT, "f(`a`);", want);

    // `this` is no parameter, and others don't matter.
    let [base, changed] =
        ["T", "T extends string"].map(|t| func(t, "this: void, n: number, x: T, y = 1"));
    found([&base, &changed], IMPORT, "f(2, 1);", ["f", "string", "a use with `1`"]);
    // Type arguments need no literals.
    let [base, changed] = ["T", "T extends string"].map(|t| func(t, "...x: T[]"));
    let want = ["f", "string", "a use with `number`"];
    found([&base, &changed], IMPORT, "f<number>(n, m);", want);
}

#[test]
fn one_finding_per_file() {
    let u = user(IMPORT, "f(1);\n\nf<number>(n);");
    let files = [("a.ts", [F, F_S, F]), ("u.ts", ["", "", &u])];
    let want = "made `T` of `f` extend `string`, but {} added uses that don't fit at lines 3, 5";
    assert_found("two uses", &files, "u.ts", "f", want);
}

#[test]
fn other_constraints_are_unclear() {
    for constraint in [
        "A",
        "'a' | 'b'",
        "string | A",
        "string & A",
        "object",
        "any",
        "unknown",
        "never",
        "null",
        "bigint",
        "{ a: 1 }",
        "keyof X",
    ] {
        let list = format!("<T extends {constraint}>");
        silent([K, &K.replace("<T>", &list)], "export let k: K<number>;");
        silent([F, &F.replace("<T>", &list)], "f(1);");
        // Also as the old one.
        silent([&K.replace("<T>", &list), K_S], "export let k: K<number>;");
    }
}

#[test]
fn other_type_arguments_are_unclear() {
    for arg in [
        "A",
        "Array<number>",
        "number[]",
        "any",
        "never",
        "unknown",
        "null",
        "undefined",
        "1n",
        "bigint",
        "number | any",
        "number | null",
        "typeof f",
    ] {
        silent([K, K_S], &format!("export let k: K<{arg}>;"));
        silent([F, F_S], &format!("f<{arg}>(x);"));
    }
}

#[test]
fn other_calls_are_unclear() {
    for code in [
        "f(...xs);",
        "f(1, ...xs);",
        "f<number>(...xs);",
        "f(n);",
        "f(null);",
        "f(undefined);",
        "f(1 as any);",
        "f(1n);",
        "f(-1n);",
        "f(!1);",
        "f(1 + 1);",
        "f([1]);",
        "f(g(1));",
        "f`a`;",
        "x.y.f(1);",
        "x.f(1);",
        "new f(1);",
        // Wrong before the merge.
        "f();",
        "f(1, 2);",
        "f<number>();",
        "f<number>('a');",
        "f<number, string>(1);",
    ] {
        silent([F, F_S], code);
    }
    for (params, code) in [
        ("x: T[]", "f(1);"),
        ("x: T | null", "f(1);"),
        ("x: T, y: T", "f(1, 'a');"),
        ("x: T, y: T", "f(1, n);"),
        ("x: T, y: T[]", "f(1, n);"),
        ("x: T, y: string", "f(1, 2);"),
        ("...x: T[]", "f(1);"),
        ("x: T, ...y: T[]", "f(1);"),
        ("x: string", "f('a');"),
        ("x", "f(1);"),
    ] {
        let [base, changed] = ["T", "T extends string"].map(|t| func(t, params));
        silent([&base, &changed], code);
    }
    // The parameters changed too.
    let changed = func("T extends string", "x: T | number");
    silent([&func("T", "x: T"), &changed], "f(1);");
    // So did the number of type parameters.
    let changed = func("T extends string, U", "x: T");
    silent([&func("T", "x: T"), &changed], "f(1);");
}

#[test]
fn overloads_and_names_bound_twice_are_unclear() {
    let overload = "export function f(x: number): number;\n";
    let [base, changed] = [F, F_S].map(|f| format!("{overload}{f}"));
    silent([&base, &changed], "f(1);");
    let [base, changed] = [F, F_S].map(|f| f.replace("export", "export declare"));
    let [base, changed] = [base, changed].map(|f| f.replace(" {\n  return x;\n}", ";"));
    silent([&base, &changed], "f(1);");
    let more = "export namespace f {\n  export const a = 1;\n}\n";
    let [base, changed] = [F, F_S].map(|f| format!("{f}{PAD}{more}"));
    silent([&base, &changed], "f(1);");
    let more = "export interface K<T> {\n  b: T;\n}\n";
    let [base, changed] = [K, K_S].map(|k| format!("{k}{PAD}{more}"));
    silent([&base, &changed], "export let k: K<number>;");

    for code in [
        "export function g(f: any) {\n  f(1);\n}",
        "export function g() {\n  const f = h;\n  f(1);\n}",
        "export namespace N {\n  function f(x: number) {}\n  f(1);\n}",
    ] {
        silent([F, F_S], code);
    }
    let code = "export function g<K>() {\n  let k: K<number>;\n}";
    silent([K, K_S], code);
}

#[test]
fn a_use_that_was_already_broken() {
    let old = user(IMPORT, "f(1);");
    let more = format!("{old}{PAD}f(2);\n");
    let a = ("a.ts", [F, F_S, F]);
    assert_silent("on the changing side", &[a, ("u.ts", [&old, &old, &more])]);
    assert_silent("added by both", &[a, ("u.ts", ["", &old, &old])]);
    assert_silent("in base", &[a, ("u.ts", [&old, &old, &old])]);
    assert_silent("both on one side", &[a, ("u.ts", ["", &old, ""])]);

    // It never fitted.
    let [string, number] = ["string", "number"].map(|t| func(&format!("T extends {t}"), "x: T"));
    silent([&number, &string], "f(true);");
    silent([&number, &string], "f<boolean>(x);");
}

#[test]
fn a_use_that_fits() {
    let code = "export let k: K<string>;\nexport let l: K<'a'>;";
    silent([K, K_S], code);
    silent([F, F_S], "f('a');\nf(`a`);\nf<string>('a');");
    let both = F.replace("<T>", "<T extends string | number>");
    silent([F, &both], "f(1);");
    silent([F_S, &both], "f('a');");
    silent([F_S, F], "f('a');");

    // The use was wrong on its own side.
    let u = user(IMPORT, "f(1);");
    let files = [("a.ts", [F, F_S, F_S]), ("u.ts", ["", "", &u])];
    assert_silent("both sides changed it", &files);
}

#[test]
fn other_unclear_cases() {
    for comment in ["@ts-ignore", "@ts-expect-error", "@ts-nocheck"] {
        silent([F, F_S], &format!("// {comment}\nf(1);"));
    }
    let js = "import { f } from './a';\n\nf(1);\n";
    let files = [("a.ts", [F, F_S, F]), ("u.js", ["", "", js])];
    assert_silent("js", &files);
    let u = user("import { f } from './other';", "f(1);");
    let files = [("a.ts", [F, F_S, F]), ("u.ts", ["", "", &u])];
    assert_silent("another module", &files);
}
