//! A `switch` whose `default` passes the subject to a function that takes a
//! `never`, added without the member the other side adds: git merges it clean
//! and it no longer compiles (bead yonk-1lp83.232).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the switch.
type File<'a> = (&'a str, [&'a str; 3]);

const S: &str = "export type S = 'a' | 'b';\n";
const S_C: &str = "export type S = 'a' | 'b' | 'c';\n";
const HELPER: &str =
    "export function assertNever(x: never): never {\n  throw new Error(String(x));\n}\n";
/// The clauses of a switch that is complete before the merge.
const OLD: &str = "case 'a': return 1;\ncase 'b': return 2;";
const CALL: &str = "default: return assertNever(s);";
/// The file of the bead that uses the type.
const U: &str = "import { S, assertNever } from './s.js';\nexport function f(s: S): number {\n  \
                 switch (s) {\n    case 'a':\n      return 1;\n    case 'b':\n      return 2;\n    \
                 default:\n      return assertNever(s);\n  }\n}\n";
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

/// The versions of a file with `head` below the type.
fn home(head: &str) -> [String; 3] {
    let (base, member) = (format!("{S}{head}"), format!("{S_C}{head}"));
    [base.clone(), member, base]
}

fn strs(versions: &[String; 3]) -> [&str; 3] {
    versions.each_ref().map(String::as_str)
}

/// A function with the parameter `parameter` and a switch on `s`.
fn on(parameter: &str, clauses: &str, default: &str) -> String {
    format!("function f({parameter}) {{\nswitch (s) {{\n{clauses}\n{default}\n}}\n}}\n")
}

/// One file: the type, then `helper`, then the added switch.
fn one_file(helper: &str, added: &str) -> [String; 3] {
    let [base, member, _] = home(&format!("\n{helper}\n"));
    let switch = format!("{base}{added}");
    [base, member, switch]
}

/// The switch in one file with its type and `helper`: found, on the line of the
/// first of `at` after the switch.
fn found_in_one(name: &str, helper: &str, added: &str, at: &str) {
    let versions = one_file(helper, added);
    let text = &versions[2];
    let switch = text.find("switch (").unwrap();
    let offset = switch + text[switch..].find(at).unwrap();
    let line = text[..offset].matches('\n').count() + 1;
    for path in ["x.ts", "x.tsx"] {
        let file = (path, strs(&versions));
        assert_found(name, &[file], path, "S", &format!("{FOUND} (line {line})"));
    }
}

fn silent_in_one(name: &str, helper: &str, added: &str) {
    let versions = one_file(helper, added);
    assert_silent(name, &[("x.ts", strs(&versions))]);
}

/// The bead's `s.ts` with `helper`, beside the added file `user`.
fn silent_with(name: &str, helper: &str, user: &str, more: &[File]) {
    let s = home(helper);
    let mut files = vec![("s.ts", strs(&s)), ("u.ts", ["", "", user])];
    files.extend(more);
    assert_silent(name, &files);
}

#[test]
fn bead_case() {
    let s = home(HELPER);
    let u = "export const u = 0;\n";
    // The bead's side replaces the only line of the file.
    let files = [("s.ts", strs(&s)), ("u.ts", [u, u, U])];
    assert_found("bead", &files, "u.ts", "S", &format!("{FOUND} (line 9)"));
}

#[test]
fn reported_calls() {
    #[rustfmt::skip]
    let table = [
        ("return", CALL, "return assertNever"),
        ("call", "default: assertNever(s);", "assertNever"),
        ("throw", "default: throw assertNever(s);", "throw"),
        ("return in a block", "default: {\nreturn assertNever(s);\n}", "return assertNever"),
        ("call in a block", "default: {\nassertNever(s);\n}", "assertNever"),
        ("throw in a block", "default: {\nthrow assertNever(s);\n}", "throw"),
        ("comments", "default:\n// Never.\nreturn assertNever(/* all done */ s);", "return assertNever"),
        ("later argument", "default: return assertNever(s, g());", "return assertNever"),
    ];
    for (name, default, at) in table {
        found_in_one(name, HELPER, &on("s: S", OLD, default), at);
    }
    let first = on("s: S", CALL, OLD);
    found_in_one("default first", HELPER, &first, "return assertNever");
}

#[test]
fn reported_functions() {
    let fail = "function fail(m: string, x: never) {\n  throw m;\n}\n";
    for call in ["fail('m', s)", "fail(m, s)", "fail(1, s)"] {
        let added = on("s: S, m: string", OLD, &format!("default: throw {call};"));
        found_in_one(call, fail, &added, "throw fail");
    }

    let s = home("");
    let s = ("src/s.ts", strs(&s));
    let line = format!("{FOUND} (line 10)");
    let third = U.replace(
        "import { S, assertNever } from './s.js';",
        "import type { S } from './s';\nimport { assertNever } from '../lib/never';",
    );
    let helper = ("lib/never.ts", ["", "", HELPER]);
    let files = [s, helper, ("src/u.ts", ["", "", third.as_str()])];
    assert_found("third file", &files, "src/u.ts", "S", &line);
    let old = ("lib/never.ts", [HELPER; 3]);
    let files = [s, old, ("src/u.ts", ["", "", third.as_str()])];
    assert_found("old third file", &files, "src/u.ts", "S", &line);

    let s = home(HELPER);
    let alias = U
        .replace("S, assertNever", "S, assertNever as no")
        .replace("return assertNever", "return no");
    let files = [("s.ts", strs(&s)), ("u.ts", ["", "", alias.as_str()])];
    assert_found("alias", &files, "u.ts", "S", &format!("{FOUND} (line 9)"));
}

#[test]
fn reported_enum() {
    let base = format!("export enum E {{\n  A = 'a',\n  B = 'b',\n}}\n{HELPER}");
    let member = base.replace("  B = 'b',\n", "  B = 'b',\n  C = 'c',\n");
    let user = U
        .replace("{ S,", "{ E,")
        .replace("s: S", "s: E")
        .replace("'a'", "E.A")
        .replace("'b'", "E.B");
    let files = [("s.ts", [&*base, &member, &base]), ("u.ts", ["", "", &user])];
    let want = FOUND.replace("`\"c\"` to `S`", "`E.C`");
    assert_found("enum", &files, "u.ts", "E", &format!("{want} (line 9)"));
}

/// "A function whose parameter is not exactly `never`, is overloaded or
/// generic."
#[test]
fn doubt_about_the_function() {
    for parameters in [
        "x: string",
        "x: unknown",
        "x: never[]",
        "x?: never",
        "x: never | null",
        "x: never = g()",
        "...x: never[]",
        "x",
        "this: never, x: unknown",
        "this: void, x: never",
        "{ x }: never",
        "y: unknown, x: never",
        "",
    ] {
        let helper = format!("function assertNever({parameters}) {{\n  throw 'never';\n}}\n");
        silent_in_one(parameters, &helper, &on("s: S", OLD, CALL));
    }
    let good = "function assertNever(x: never): never {\n  throw x;\n}\n";
    #[rustfmt::skip]
    let table = [
        ("generic", good.replace("(x", "<T>(x")),
        ("overloaded", format!("function assertNever(x: never): never;\nfunction assertNever(x: string): never;\n{good}")),
        ("arrow", "const assertNever = (x: never) => { throw x; };\n".to_string()),
        ("nested", format!("function g() {{\n{good}}}\n")),
        ("ambient", "declare function assertNever(x: never): never;\n".to_string()),
        ("merged namespace", format!("{good}namespace assertNever {{\n  export const a = 1;\n}}\n")),
    ];
    for (name, helper) in table {
        silent_in_one(name, &helper, &on("s: S", OLD, CALL));
    }

    // The side that adds the member also lets the function take it.
    let base = format!("{S}{HELPER}");
    let member = format!("{S_C}{}", HELPER.replace("x: never", "x: unknown"));
    let files = [("s.ts", [&*base, &member, &base]), ("u.ts", ["", "", U])];
    assert_silent("loosened", &files);
}

/// "A function that can't be found in the merge."
#[test]
fn function_not_found() {
    let both = "import { S, assertNever } from './s.js';";
    let from = |import: &str| U.replace(both, &format!("import {{ S }} from './s.js';\n{import}"));
    #[rustfmt::skip]
    let table = [
        ("not imported", from("")),
        ("package", from("import { assertNever } from 's';")),
        ("path alias", from("import { assertNever } from '@/s';")),
        ("absent file", from("import { assertNever } from './gone';")),
        ("default import", from("import assertNever from './s.js';")),
        ("another name", from("import { other as assertNever } from './s.js';")),
        ("shadowed", U.replace("s: S)", "s: S, assertNever: G)")),
        ("shadowed elsewhere", format!("{U}function g(assertNever: G) {{}}\n")),
    ];
    for (name, user) in &table {
        silent_with(name, HELPER, user, &[]);
    }
    let private = HELPER.replace("export ", "");
    silent_with("not exported", &private, U, &[]);
    let listed = format!("{private}export {{ assertNever }};\n");
    silent_with("exported in a list", &listed, U, &[]);
    let default = HELPER.replace("export ", "export default ");
    silent_with("default export", &default, U, &[]);

    let user = from("import { assertNever } from './n';");
    let barrel = "export { assertNever } from './s';\n";
    silent_with("barrel", HELPER, &user, &[("n.ts", [barrel; 3])]);
    let two = [("n.ts", [HELPER; 3]), ("n/index.ts", [HELPER; 3])];
    silent_with("two files of that path", "", &user, &two);
    let augment = "import './n';\ndeclare module './n' {\n  export function assertNever(x: string): \
                   never;\n}\n";
    let more = [("n.ts", [HELPER; 3]), ("d.ts", [augment; 3])];
    silent_with("declare module", "", &user, &more);

    // Without the doubt, the same files have a finding.
    let s = home("");
    let files = [
        ("s.ts", strs(&s)),
        ("u.ts", ["", "", user.as_str()]),
        ("n.ts", [HELPER; 3]),
    ];
    assert_found("control", &files, "u.ts", "S", &format!("{FOUND} (line 10)"));
}

/// "A subject that may be narrowed before the switch", and calls that may not
/// be a `never` check.
#[test]
fn doubt_about_the_call() {
    let good = on("s: S, q: Q", OLD, CALL);
    let before = |code: &str| good.replace("switch", &format!("{code}\nswitch"));
    #[rustfmt::skip]
    let table = [
        ("narrowed", before("if (s === 'c') return 0;")),
        ("reassigned", before("s = 'a';")),
        ("after return", before("return 0;")),
        ("falls through", on("s: S", "case 'a': return 1;\ncase 'b':", CALL)),
        ("optional parameter", on("s?: S", OLD, CALL)),
        ("ts-nocheck", format!("// @ts-nocheck\n{good}")),
    ];
    for (name, added) in table {
        silent_in_one(name, HELPER, &added);
    }
    for default in [
        "default: return assertNever(s as never);",
        "default: return assertNever(s!);",
        "default: return assertNever((s));",
        "default: return assertNever(q);",
        "default: return assertNever();",
        "default: return assertNever(...s);",
        "default: return assertNever(s, ...q);",
        "default: return assertNever(s, s);",
        "default: return assertNever((s = 'a'), s);",
        "default: return assertNever<S>(s);",
        "default: return assertNever`${s}`;",
        "default: return new assertNever(s);",
        "default: return q.assertNever(s);",
        "default: return await assertNever(s);",
        "default: return q, assertNever(s);",
        "default: return assertNever(s) + 1;",
        "default: return;",
        "default: assertNever(s); break;",
        "default: q(); return assertNever(s);",
        "default: { assertNever(s); return 0; }",
        "default: { assertNever(s); } break;",
        "default: if (q) assertNever(s);",
        "default: {\n// @ts-ignore\nreturn assertNever(s);\n}",
        "default: {\n// @ts-expect-error later\nreturn assertNever(s);\n}",
        "default: return assertNever(\n// @ts-ignore\ns);",
    ] {
        let added = on("s: S, q: Q", OLD, default).replace("function f", "async function f");
        silent_in_one(default, HELPER, &added);
    }
}

#[test]
fn already_broken_or_not_new() {
    let s = home(HELPER);
    let s: File = ("s.ts", strs(&s));
    let pad = "\nfunction pad() {\n  one();\n  two();\n}\n";
    let edited = format!("{U}{pad}");
    let lacks_b = U.replace("    case 'b':\n      return 2;\n", "");
    let lacks_b_edited = format!("{lacks_b}{pad}");
    let has_c = U.replace("    default", "    case 'c':\n      return 3;\n    default");
    for (name, versions) in [
        ("one side did both", ["", U, ""]),
        ("old switch", [U; 3]),
        ("old switch left broken", [U, U, &edited]),
        ("added incomplete", ["", "", lacks_b.as_str()]),
        // Only the file of the function has a `never`.
        ("base lacks one", [&lacks_b, &lacks_b, &lacks_b_edited]),
        ("has the member", ["", "", &has_c]),
    ] {
        assert_silent(name, &[s, ("u.ts", versions)]);
    }
    let base = format!("{S}{HELPER}");
    let member = format!("{S_C}{HELPER}");
    let user: File = ("u.ts", ["", "", U]);
    assert_silent("no member added", &[("s.ts", [&base; 3]), user]);
    assert_silent("both add it", &[("s.ts", [&base, &member, &member]), user]);

    // The member's side is broken already, though the check can't read the
    // function there.
    let package = U.replace(
        "import { S, assertNever } from './s.js';",
        "import { S } from './s.js';\nimport { assertNever } from 'never';",
    );
    assert_silent("function moved", &[s, ("u.ts", [&package, &package, U])]);
}

/// A call that is no `never` check doesn't hide one beside it.
#[test]
fn beside_another_default() {
    let s = home(HELPER);
    let old = "import { S, assertNever } from './s.js';\nexport const g = (s: S) => {\n  switch (s) {\n    \
               case 'a': return 1;\n    default: return String(s);\n  }\n};\n";
    let new = format!("{old}\n{}", on("s: S", OLD, CALL));
    let line = new.lines().position(|l| l == CALL).unwrap() + 1;
    let files = [("s.ts", strs(&s)), ("u.ts", [old, old, &new])];
    assert_found("beside", &files, "u.ts", "S", &format!("{FOUND} (line {line})"));
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type S = 'a';\nfunction g(x: never) {}\nfunction f(s: S) { switch (s) { default: g(s) } }\n",
        "type S = 'a' | 'b';\nfunction g(x: never) {}\nfunction f(s: S) { switch (s) { default: g( } }\n",
        "type S = 'a' | 'b';\nfunction g() {}\nfunction f(s: S) { switch (s) { case 'a': return; default: g() } }\n",
        "type S = 'a' | 1;\nfunction g(: never) {}\nfunction f(s: S) { switch (s) { default: return g`x` } }\n",
        "type S = 'a';\nfunction g(: never\nfunction f(s: S) { switch (s) { default: throw g(,s) } }\n",
        "type S = 'a' | 'é';\nfunction é(x: never, ) {}\nfunction f(s: S) { switch (s) { case 'a': return; default: é('é', s) } }\n",
        "import { g } from './';\nexport function (x: never) {}\nfunction f(s: S) { switch (s) { default: { return g(s, ...) } } }\n",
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
