//! A `switch` with a `never` check in its `default` that one side adds without
//! the enum or union member the other side adds: git merges it clean and it no
//! longer compiles (bead yonk-1lp83.100).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the switch.
type File<'a> = (&'a str, [&'a str; 3]);

const E: &str = "export enum E {\n  A = \"a\",\n  B = \"b\",\n}\n";
const E_C: &str = "export enum E {\n  A = \"a\",\n  B = \"b\",\n  C = \"c\",\n}\n";
const S: &str = "export type S = \"a\" | \"b\";\n";
const S_C: &str = "export type S = \"a\" | \"b\" | \"c\";\n";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";
/// The clauses of a switch that is complete before the merge.
const OLD: &str = "case 'a': return 1;\ncase 'b': return 2;";
const NEVER: &str = "default: {\nconst x: never = s;\nreturn x;\n}";
/// The file of the bead that uses the type.
const U: &str = "import { S } from \"./a\";\n\nexport function f(s: S): number {\n  switch (s) {\n    \
                 case \"a\":\n      return 1;\n    case \"b\":\n      return 2;\n    default: {\n      \
                 const x: never = s;\n      return x;\n    }\n  }\n}\n";
const FOUND: &str =
    "added `\"c\"` to `S`, but {} added a `switch` with a `never` check that lacks it";

/// Git's clean merge of `files`, checked with the member added by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, member, switch])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*member, *switch),
                MergeSide::Theirs => (*switch, *member),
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

/// One file: the type, code neither side touches, then the added switch.
fn one_file(before: &str, after: &str, added: &str) -> [String; 3] {
    [
        format!("{before}{PAD}"),
        format!("{after}{PAD}"),
        format!("{before}{PAD}{added}"),
    ]
}

/// The line of the only `never` in `text`.
fn never_line(text: &str) -> usize {
    let (before, _) = text.split_once("never").unwrap();
    before.matches('\n').count() + 1
}

/// A function with the parameter `parameter` and a switch on `s`.
fn on(parameter: &str, clauses: &str, default: &str) -> String {
    format!("function f({parameter}) {{\nswitch (s) {{\n{clauses}\n{default}\n}}\n}}\n")
}

/// The switch in one file with its type: found, with `rest` before the line.
fn found_in_one(name: &str, before: &str, after: &str, added: &str, symbol: &str, rest: &str) {
    let versions = one_file(before, after, added);
    let line = never_line(&format!("{after}{PAD}{added}"));
    let rest = format!("{rest} (line {line})");
    for path in ["x.ts", "x.tsx"] {
        let file = (path, versions.each_ref().map(String::as_str));
        assert_found(name, &[file], path, symbol, &rest);
    }
}

fn silent_in_one(name: &str, before: &str, after: &str, added: &str) {
    let versions = one_file(before, after, added);
    assert_silent(name, &[("x.ts", versions.each_ref().map(String::as_str))]);
}

#[test]
fn bead_case() {
    let files = [("a.ts", [S, S_C, S]), ("u.ts", ["export const U = 0;\n", "export const U = 0;\n", U])];
    assert_found("bead", &files, "u.ts", "S", &format!("{FOUND} (line 10)"));
}

#[test]
fn check_of_one_file() {
    let added = on("s: S", OLD, NEVER);
    let [base, ours, theirs] = one_file(S, S_C, &added);
    let merged = format!("{S_C}{PAD}{added}");
    let found = check(Language::TypeScript, &base, &ours, &theirs, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, None);
    assert_eq!(found[0].side, Some(MergeSide::Ours));
}

#[test]
fn reported_in_one_file() {
    let wrap = |head: &str, tail: &str| format!("{head}switch (s) {{\n{OLD}\n{NEVER}\n}}\n{tail}\n");
    #[rustfmt::skip]
    let table = [
        ("function", on("s: S", OLD, NEVER)),
        ("arrow function", wrap("const f = (s: S) => {\n", "};")),
        ("method", wrap("class T {\nm(q: number, s: S) {\n", "}\n}")),
        ("closure", wrap("function f(s: S) {\nreturn () => {\n", "};\n}")),
        ("after other code", wrap("function f(s: S, o: O) {\nif (o.s) return 0;\n", "}")),
        ("in an else", wrap("function f(s: S, q: Q) {\nif (q) return 0; else {\n", "}\n}")),
        ("no block", on("s: S", OLD, "default:\nconst x: never = s;\nreturn x;")),
        ("let", on("s: S", OLD, "default:\nlet x: never = s;")),
        ("break after the block", on("s: S", OLD, "default: {\nconst x: never = s;\n}\nbreak;")),
        ("comments", on("s: S", OLD, "// All done.\ndefault: {\n// Never.\nconst x: never = s;\n}")),
        ("default first", on("s: S", NEVER, OLD)),
        ("default between", on("s: S", "case 'a': return 1;", &format!("{NEVER}\ncase 'b': return 2;"))),
        ("breaks", on("s: S", "case 'a': g(); break;\ncase 'b': g(); break;", NEVER)),
        ("block that breaks", on("s: S", "case 'a':\ncase 'b': { g(); break; }", NEVER)),
        ("throw", on("s: S", "case 'a':\ncase 'b': throw e;", NEVER)),
        ("double parentheses", on("s: S", OLD, NEVER).replace("(s) {", "((s)) {")),
    ];
    for (name, added) in table {
        found_in_one(name, S, S_C, &added, "S", FOUND);
    }
}

#[test]
fn reported_members() {
    let numbers = ("type S = 1 | 2;\n", "type S = 1 | 2 | 3;\n");
    let cases = "case 1: return 1;\ncase 2: return 2;";
    let want = FOUND.replace("\"c\"", "3");
    found_in_one("numbers", numbers.0, numbers.1, &on("s: S", cases, NEVER), "S", &want);

    // A number and the string of its digits are two members.
    let after = "type S = 1 | 2 | '2';\n";
    let want = FOUND.replace("\"c\"", "\"2\"");
    found_in_one("number and string", numbers.0, after, &on("s: S", cases, NEVER), "S", &want);

    let want = FOUND.replace("`\"c\"` to `S`", "`E.C`");
    let cases = "case E.A: return 1;\ncase E['B']: return 2;";
    let added = on("s: E", cases, NEVER);
    found_in_one("enum", E, E_C, &added, "E", &want);
    let implicit = ("enum E {\n  A,\n  B,\n}\n", "enum E {\n  A,\n  B,\n  C,\n}\n");
    found_in_one("implicit values", implicit.0, implicit.1, &added, "E", &want);
    let mixed = "enum E {\n  A,\n  B,\n  C = '1',\n}\n";
    found_in_one("same digits", implicit.0, mixed, &added, "E", &want);

    let two = "export type S = \"a\" | \"b\" | \"c\" | \"d\";\n";
    let want = FOUND
        .replace("`\"c\"`", "`\"c\"`, `\"d\"`")
        .replace("lacks it", "lacks them");
    found_in_one("two members", S, two, &on("s: S", OLD, NEVER), "S", &want);
}

#[test]
fn reported_across_files() {
    let a = ("src/a.ts", [S, S_C, S]);
    let line_10 = format!("{FOUND} (line 10)");
    let ty = U.replace("import {", "import type {");
    assert_found("import type", &[a, ("src/u.ts", ["", "", &ty])], "src/u.ts", "S", &line_10);

    let alias = U.replace("{ S } from \"./a\"", "{ S as T } from \"../a\"").replace("s: S", "s: T");
    let files = [a, ("src/b/u.tsx", ["", "", &alias])];
    assert_found("alias", &files, "src/b/u.tsx", "S", &line_10);

    let old = "import { S } from \"./a\";\n\nexport const g = (s: S) => s;\n";
    let added = on("s: S", OLD, NEVER);
    let new = format!("{old}\n{added}");
    let want = format!("{FOUND} (line {})", never_line(&new));
    let files = [a, ("src/u.ts", [old, old, &new])];
    assert_found("into an old file", &files, "src/u.ts", "S", &want);
}

/// "A `default` without a `never` check."
#[test]
fn no_never_check() {
    for default in [
        "",
        "default: return 0;",
        "default: {}",
        "default: {\nconst x: string = s;\n}",
        "default: {\nconst x = s;\nconst n: never[] = [];\n}",
        "default: {\nconst x: never = q;\n}",
        "default: {\nconst x: never = s as never;\n}",
        "default: {\nconst x: never = s, y = 1;\n}",
        "default: {\ng();\nconst x: never = s;\n}",
        "default: {\nif (q) {\nconst x: never = s;\n}\n}",
    ] {
        silent_in_one(default, S, S_C, &on("s: S", OLD, default));
    }
}

/// "Count only a parameter annotated with its name."
#[test]
fn subject_of_unsure_type() {
    for parameter in [
        "s",
        "s?: S",
        "s: S | null",
        "s: S[]",
        "s: Exclude<S, 'c'>",
        "s: S = 'a'",
        "{ s }: { s: S }",
        "...s: S",
        "s: T",
        "s: string",
    ] {
        silent_in_one(parameter, S, S_C, &on(parameter, OLD, NEVER));
    }
    let generic = on("s: S", OLD, NEVER).replace("f(", "f<S>(");
    silent_in_one("generic", S, S_C, &generic);
    let local = on("", OLD, NEVER).replace("switch", "const s: S = g();\nswitch");
    silent_in_one("local", S, S_C, &local);
    let property = on("o: { s: S }", OLD, NEVER)
        .replace("(s)", "(o.s)")
        .replace("= s;", "= o.s;");
    silent_in_one("property", S, S_C, &property);
    let call = on("s: S", OLD, NEVER).replace("(s)", "(g(s))");
    silent_in_one("call", S, S_C, &call);
}

/// "A union that is not made of string or number literals only."
#[test]
fn other_unions() {
    for member in [
        "string", "null", "undefined", "true", "`x${string}`", "{ k: 1 }", "T", "-1", "1.5", "0x10", "1n",
    ] {
        let before = format!("type S = 'a' | 'b' | {member};\n");
        let after = format!("type S = 'a' | 'b' | {member} | 'c';\n");
        silent_in_one(member, &before, &after, &on("s: S", OLD, NEVER));
        let after = format!("type S = 'a' | 'b' | {member};\n");
        silent_in_one(member, "type S = 'a' | 'b';\n", &after, &on("s: S", OLD, NEVER));
    }
    let generic = ("type S<T> = 'a' | 'b';\n", "type S<T> = 'a' | 'b' | 'c';\n");
    silent_in_one("generic alias", generic.0, generic.1, &on("s: S", OLD, NEVER));
    let computed = E_C.replace("\"c\"", "g()");
    let added = on("s: E", "case E.A: return 1;\ncase E.B: return 2;", NEVER);
    silent_in_one("computed value", E, &computed, &added);
    let twin = E_C.replace("\"c\"", "\"a\"");
    silent_in_one("member with an old value", E, &twin, &added);
}

#[test]
fn doubt_about_the_switch() {
    let before = |code: &str| on("s: S, q: Q", OLD, NEVER).replace("switch", &format!("{code}\nswitch"));
    let good = on("s: S", OLD, NEVER);
    #[rustfmt::skip]
    let table = [
        ("narrowed", before("if (s === 'c') return 0;")),
        ("reassigned", before("s = 'a';")),
        ("guarded", before("if (!g(s)) return 0;")),
        ("shadowed", good.replace("switch", "{ const s = g(); }\nswitch")),
        ("shadowed later", format!("{}var s: S;\n}}\n", good.trim_end().trim_end_matches('}'))),
        ("after return", before("return 0;")),
        ("after throw", before("throw q;")),
        ("after break", before("for (;;) {\nbreak;").replace("\n}\n}\n", "\n}\n}\n}\n")),
        ("block after return", before("return 0;\n{").replace("\n}\n}\n", "\n}\n}\n}\n")),
        ("loop increment", format!("function f(s: S) {{\nfor (;; (() => {{\nswitch (s) {{\n{OLD}\n{NEVER}\n}}\n}})()) {{\n\
            if (s === 'c') return;\n}}\n}}\n")),
        ("unreadable case", on("s: S", &format!("{OLD}\ncase K: return 3;"), NEVER)),
        ("cast case", on("s: S", &format!("{OLD}\ncase 'c' as S: return 3;"), NEVER)),
        ("escaped case", on("s: S", &format!("{OLD}\ncase '\\x63': return 3;"), NEVER)),
        ("another enum's case", on("s: S", &format!("{OLD}\ncase F.C: return 3;"), NEVER)),
        ("falls through", on("s: S", "case 'a': return 1;\ncase 'b':", NEVER)),
        ("may fall through", on("s: S", "case 'a': return 1;\ncase 'b': if (q) break;", NEVER)),
        ("ts-ignore", on("s: S", OLD, "default: {\n// @ts-ignore\nconst x: never = s;\n}")),
        ("ts-expect-error", on("s: S", OLD, "default: {\n// @ts-expect-error later\n// More.\nconst x: never = s;\n}")),
        ("ts-ignore above the line", on("s: S", OLD, "// @ts-ignore\ndefault: { const x: never = s; }")),
        ("ts-nocheck", format!("// @ts-nocheck\n{good}")),
        ("namespace", format!("namespace N {{\n{good}}}\n")),
        ("type bound twice", format!("{good}function g<S>(q: S) {{}}\n")),
    ];
    for (name, added) in table {
        silent_in_one(name, S, S_C, &added);
    }
}

#[test]
fn doubt_about_the_type() {
    let a: File = ("a.ts", [S, S_C, S]);
    let from = |import: &str| U.replace("import { S } from \"./a\";", import);
    let other = from("import { S } from './other';");
    for (name, text) in [
        ("package", &from("import { S } from 'a';")),
        ("path alias", &from("import { S } from '@/a';")),
        ("default import", &from("import S from './a';")),
        ("not imported", &from("export {};")),
        ("own type", &from("type S = 'a' | 'b';")),
    ] {
        assert_silent(name, &[a, ("u.ts", ["", "", text])]);
    }
    let namespace = from("import * as a from './a';").replace("s: S", "s: a.S");
    assert_silent("namespace import", &[a, ("u.ts", ["", "", &namespace])]);
    let user: File = ("u.ts", ["", "", &other]);
    assert_silent("another file", &[a, ("other.ts", ["", "", S]), user]);
    let barrel = "export { S } from './a';\n";
    assert_silent("barrel", &[a, ("other.ts", [barrel; 3]), user]);
    let user: File = ("u.ts", ["", "", U]);
    assert_silent("two files of that path", &[a, ("a/index.ts", [S; 3]), user]);
    let augment = "import './a';\ndeclare module './a' {\n  interface X { s: S }\n}\n";
    assert_silent("declare module", &[a, ("d.ts", [augment; 3]), user]);
    let private = S.replace("export ", "");
    let private_c = S_C.replace("export ", "");
    assert_silent("not exported", &[("a.ts", [&private, &private_c, &private]), user]);
}

#[test]
fn already_broken_or_not_new() {
    let a: File = ("a.ts", [S, S_C, S]);
    let edited = format!("{U}{PAD}");
    let lacks_b = U.replace("    case \"b\":\n      return 2;\n", "");
    let lacks_b_edited = format!("{lacks_b}{PAD}");
    let has_c = U.replace("    default", "    case \"c\":\n      return 3;\n    default");
    for (name, versions) in [
        ("added incomplete", ["", "", lacks_b.as_str()]),
        ("base lacks one", [&lacks_b, &lacks_b, &lacks_b_edited]),
        ("old switch left broken", [U, U, &edited]),
        ("old switch", [U; 3]),
        ("one side did both", ["", U, ""]),
        ("has the member", ["", "", &has_c]),
    ] {
        assert_silent(name, &[a, ("u.ts", versions)]);
    }
    // A second switch beside one that the member's side left broken.
    let second = format!("{U}\n{}", on("s: S", OLD, NEVER));
    assert_silent("beside a broken one", &[a, ("u.ts", [U, U, &second])]);
    let user: File = ("u.ts", ["", "", U]);
    assert_silent("no member added", &[("a.ts", [S; 3]), user]);
    assert_silent("both add the member", &[("a.ts", [S, S_C, S_C]), user]);
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type S = | ;\nfunction f(s: S) { switch (s) { default: const x: never = s; } }\n",
        "type S = 'a';\nfunction f(s: S) { switch (s) {} const x: never = s; }\n",
        "type S = 'a' | 1;\nfunction f(s: S) { switch (s) { case : default: { const x: never = s } } }\n",
        "type S = 'a' | 99999999999999999999;\nfunction f(s: ) { switch (s) { case 'a': default: const x: never = ; } }\n",
        "type S = 'a' | 'b'\nfunction f(s: S { switch () { case 'a' return; default: const : never = s\n",
        "type S = '';\nfunction f(s: S) { switch (s { case '': return; default: const x: never = s; }\n",
        "enum É { 'é' = 'é' }\nfunction f(é: É) { switch (é) { case É['é']: return; default: const x: never = é; } }\n",
        "enum É { 'é' = 'é', 'ü' = 9007199254740991, Z }\nswitch (é) { case É.: default: const x: never = é; }\n",
        "enum S { A\nconst f = s => { switch (s) { default: default: const x: never = s; } }\n",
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
