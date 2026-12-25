//! A `switch (s.kind)` on a union of object types that ends in a `never` check
//! of `s`, or a switch that ends in `s satisfies never`, added without the case
//! for the member the other side adds: git merges it clean and it no longer
//! compiles (bead yonk-1lp83.297).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that adds the member, and
/// that of the side that adds the switch.
type File<'a> = (&'a str, [&'a str; 3]);

const S: &str = "export type S = { kind: \"a\"; n: number } | { kind: \"b\"; m: number };\n";
const S_C: &str = "export type S = { kind: \"a\"; n: number } | { kind: \"b\"; m: number } | { \
                   kind: \"c\"; k: number };\n";
const N: &str = "export function never(x: never): never {\n  throw new Error(String(x));\n}\n";
const Z: &str = "export function z(): number {\n  return 0;\n}\n";
/// The clauses of a switch that is complete before the merge.
const OLD: &str = "case 'a': return 1;\ncase 'b': return 2;";
const CALL: &str = "default: return never(s);";
const SATISFIES: &str = "default: s satisfies never;";
const LACKS: &str = "but {} added a `switch` with a `never` check that lacks it";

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

/// A function with the parameters `parameters` and a switch on `subject`.
fn on(parameters: &str, subject: &str, clauses: &str, default: &str) -> String {
    format!("function f({parameters}) {{\nswitch ({subject}) {{\n{clauses}\n{default}\n}}\n}}\n")
}

/// One file: the type, then `never`, then the added switch.
fn one_file(base: &str, member: &str, added: &str) -> [String; 3] {
    let home = |ty: &str| format!("{ty}\n{N}\n");
    [home(base), home(member), format!("{}{added}", home(base))]
}

fn strs(versions: &[String; 3]) -> [&str; 3] {
    versions.each_ref().map(String::as_str)
}

/// Found on the line of the first of `at` after the switch, with `what` as the
/// added member.
fn found_in_one(name: &str, types: [&str; 2], added: &str, at: &str, symbol: &str, what: &str) {
    let versions = one_file(types[0], types[1], added);
    // The merged file.
    let text = format!("{}{added}", versions[1]);
    let switch = text.find("switch (").unwrap();
    let offset = switch + text[switch..].find(at).unwrap();
    let line = text[..offset].matches('\n').count() + 1;
    for path in ["x.ts", "x.tsx"] {
        let file = (path, strs(&versions));
        let rest = format!("added {what}, {LACKS} (line {line})");
        assert_found(name, &[file], path, symbol, &rest);
    }
}

fn silent_in_one(name: &str, types: [&str; 2], added: &str) {
    let versions = one_file(types[0], types[1], added);
    assert_silent(name, &[("x.ts", strs(&versions))]);
}

const KIND_C: &str = "`kind: \"c\"` to `S`";

/// The bead's `ts-never-member`. This passes the unchanged `n.ts` too, as a
/// caller that has it can: `yonk check` passes changed files only, and is silent
/// without it (see `function_not_in_the_merge`).
#[test]
fn bead_member() {
    let head = format!("import {{ S }} from \"./a\";\nimport {{ never }} from \"./n\";\n\n{Z}");
    let user = format!(
        "{head}\nexport function f(s: S): number {{\n  switch (s.kind) {{\n    case \"a\":\n      \
         return 1;\n    case \"b\":\n      return 2;\n    default:\n      return never(s);\n  \
         }}\n}}\n"
    );
    let files = [
        ("a.ts", [S, S_C, S]),
        ("n.ts", [N; 3]),
        ("b.ts", [&head, &head, &user]),
    ];
    let rest = format!("added {KIND_C}, {LACKS} (line 15)");
    assert_found("member", &files, "b.ts", "S", &rest);
}

/// The bead's `ts-never-satisfies`.
#[test]
fn bead_satisfies() {
    let base = "export type S = \"a\" | \"b\";\n";
    let member = "export type S = \"a\" | \"b\" | \"c\";\n";
    let head = format!("import {{ S }} from \"./a\";\n\n{Z}");
    let user = format!(
        "{head}\nexport const f = (s: S): number => {{\n  switch (s) {{\n    case \"a\":\n      \
         return 1;\n    case \"b\":\n      return 2;\n    default:\n      s satisfies never;\n      \
         return 3;\n  }}\n}};\n"
    );
    let files = [
        ("a.ts", [base, member, base]),
        ("b.ts", [&head, &head, &user]),
    ];
    let rest = format!("added `\"c\"` to `S`, {LACKS} (line 14)");
    assert_found("satisfies", &files, "b.ts", "S", &rest);
}

#[test]
fn reported_checks() {
    #[rustfmt::skip]
    let table = [
        ("call", CALL, "return never"),
        ("call in a block", "default: {\nnever(s);\n}", "never(s)"),
        ("const", "default: const x: never = s; return x;", "const x"),
        ("satisfies", SATISFIES, "s satisfies"),
        ("satisfies, then more", "default:\ns satisfies never;\nreturn 0;", "s satisfies"),
        ("return satisfies", "default: return s satisfies never;", "return s"),
        ("throw satisfies", "default: throw s satisfies never;", "throw s"),
        ("block satisfies", "default: {\n// Never.\ns /* all */ satisfies never;\nreturn 0;\n}", "s /*"),
    ];
    for (name, default, at) in table {
        let added = on("s: S", "s.kind", OLD, default);
        found_in_one(name, [S, S_C], &added, at, "S", KIND_C);
    }
    let first = on("s: S", "(s.kind)", SATISFIES, OLD);
    found_in_one("default first", [S, S_C], &first, "s satisfies", "S", KIND_C);
}

#[test]
fn reported_types() {
    let number = |s: &str| {
        s.replace("\"a\"", "1")
            .replace("\"b\"", "2")
            .replace("\"c\"", "3")
    };
    let (n, n_c) = (number(S), number(S_C));
    let added = on("s: S", "s.kind", "case 1: return 1;\ncase 2: return 2;", CALL);
    let what = "`kind: 3` to `S`";
    found_in_one("numbers", [&n, &n_c], &added, "return never", "S", what);

    let added = on("s: S", "s.kind", OLD, CALL);
    #[rustfmt::skip]
    let table = [
        ("readonly", S.replace("kind", "readonly kind"), S_C.replace("kind", "readonly kind")),
        ("quoted", S.replace("kind", "'kind'"), S_C.replace("kind", "'kind'")),
        ("lines", "type S =\n  | {\n      kind: 'a';\n    }\n  | { kind: 'b', n?: string[] };\n".to_string(),
         "type S =\n  | {\n      kind: 'a';\n    }\n  | { kind: 'b', n?: string[] } | { kind: 'c' };\n".to_string()),
        ("two arms of one kind", format!("{} | {{ kind: 'a'; z: 1 }};\n", S.trim_end().trim_end_matches(';')),
         format!("{} | {{ kind: 'a'; z: 1 }};\n", S_C.trim_end().trim_end_matches(';'))),
    ];
    for (name, base, member) in &table {
        found_in_one(name, [base, member], &added, "return never", "S", KIND_C);
    }

    let base = "enum E {\n  A = 'a',\n  B = 'b',\n}\n";
    let member = "enum E {\n  A = 'a',\n  B = 'b',\n  C = 'c',\n}\n";
    let old = "case E.A: return 1;\ncase E.B: return 2;";
    let added = on("s: E", "s", old, SATISFIES);
    found_in_one("enum", [base, member], &added, "s satisfies", "E", "`E.C`");

    let two = S_C.replace(" };\n", " } | { kind: \"d\" };\n");
    let versions = one_file(S, &two, &on("s: S", "s.kind", OLD, SATISFIES));
    let rest = "added `kind: \"c\"`, `kind: \"d\"` to `S`, but {} added a `switch` with a `never` \
                check that lacks them (line 11)";
    assert_found("two", &[("x.ts", strs(&versions))], "x.ts", "S", rest);
}

/// "A `never(..)` whose parameter is not typed `never`."
#[test]
fn function_takes_no_never() {
    let added = on("s: S", "s.kind", OLD, CALL);
    for ty in ["unknown", "string", "S", "never[]"] {
        let versions =
            one_file(S, S_C, &added).map(|text| text.replace("x: never", &format!("x: {ty}")));
        assert_silent(ty, &[("x.ts", strs(&versions))]);
    }
}

/// The check can't tell what the function takes. That holds for the bead's
/// `ts-never-member` when only its changed files are passed.
#[test]
fn function_not_in_the_merge() {
    let added = on("s: S", "s.kind", OLD, CALL);
    let user = format!("import {{ S }} from './a';\nimport {{ never }} from './n';\n{added}");
    let files = [("a.ts", [S, S_C, S]), ("b.ts", ["", "", &user])];
    assert_silent("not in the merge", &files);
}

/// "A subject that was narrowed before the switch, or assigned in it."
#[test]
fn doubt_about_the_subject() {
    let good = on("s: S, q: Q, n: N", "s.kind", OLD, SATISFIES);
    let before = |code: &str| good.replace("switch", &format!("{code}\nswitch"));
    let inside = |code: &str| good.replace("return 1;", &format!("{code} return 1;"));
    #[rustfmt::skip]
    let table = [
        ("narrowed", before("if (s.kind === 'c') return 0;")),
        ("assigned before", before("s = g();")),
        ("after return", before("return 0;")),
        ("assigned", inside("s = g();")),
        ("property assigned", inside("s.kind = 'b';")),
        ("destructured", inside("({ s } = g());")),
        ("destructured to another name", inside("({ q: s } = g());")),
        ("array", inside("[q, s] = g();")),
        ("with an operator", inside("s ||= g();")),
        ("increment", inside("s++;")),
        ("element", inside("s['n'] = 1;")),
        ("not null", inside("s!.n = 1;")),
        ("loop", inside("for (s of g()) {}")),
        ("optional chain", on("s: S", "s?.kind", OLD, SATISFIES)),
        ("subscript", on("s: S", "s['kind']", OLD, SATISFIES)),
        ("deeper", on("s: S", "s.a.kind", OLD, SATISFIES)),
        ("another property", on("s: S", "s.n", OLD, SATISFIES)),
        ("the object", on("s: S", "s", OLD, SATISFIES)),
        ("optional parameter", on("s?: S", "s.kind", OLD, SATISFIES)),
        ("falls through", on("s: S", "s.kind", "case 'a': return 1;\ncase 'b':", SATISFIES)),
        ("local", "function f(q: S) {\nconst s: S = q;\nswitch (s.kind) {\ncase 'a': return 1;\ncase 'b': return 2;\ndefault: s satisfies never;\n}\n}\n".to_string()),
    ];
    for (name, added) in table {
        silent_in_one(name, [S, S_C], &added);
    }
    // Only read, or a property of that name on something else.
    for code in ["n[s.kind] = 1;", "n[s.kind]++;", "q.s = s;", "q = s;"] {
        found_in_one(code, [S, S_C], &inside(code), "s satisfies", "S", KIND_C);
    }

    // Also for a union of literals.
    let literals = ["type S = 'a' | 'b';\n", "type S = 'a' | 'b' | 'c';\n"];
    let plain = good.replace("s.kind", "s");
    let assigned = plain.replace("return 1;", "s = 'b'; return 1;");
    silent_in_one("literal assigned", literals, &assigned);
    let what = "`\"c\"` to `S`";
    found_in_one("literal", literals, &plain, "s satisfies", "S", what);
}

#[test]
fn doubt_about_the_check() {
    for default in [
        "default: return never(s.kind);",
        "default: s.kind satisfies never;",
        "default: q satisfies never;",
        "default: s satisfies string;",
        "default: s satisfies never[];",
        "default: s as never;",
        "default: (s as never) satisfies never;",
        "default: g(s satisfies never);",
        "default: g(); s satisfies never;",
        "default: if (q) s satisfies never;",
        "default:\n// @ts-expect-error later\ns satisfies never;",
        "default: {\n// @ts-ignore\nreturn s satisfies never;\n}",
        "default: return 0;",
    ] {
        silent_in_one(default, [S, S_C], &on("s: S, q: Q", "s.kind", OLD, default));
    }
}

/// "A union whose members can't all be read, such as one with an imported part."
#[test]
fn doubt_about_the_union() {
    let added = on("s: S", "s.kind", OLD, SATISFIES);
    let arm = |arm: &str| {
        let with = |s: &str| s.replace("export type S = ", &format!("export type S = {arm} | "));
        [with(S), with(S_C)]
    };
    #[rustfmt::skip]
    let table = [
        ("imported arm", arm("D").map(|s| format!("import {{ D }} from './d';\n{s}"))),
        ("local arm", arm("D").map(|s| format!("type D = {{ kind: 'a' }};\n{s}"))),
        ("intersection", arm("(D & { kind: 'a' })")),
        ("bare intersection", arm("D & { kind: 'a' }")),
        ("generic", [S, S_C].map(|s| s.replace("type S", "type S<T>"))),
        ("optional kind", arm("{ kind?: 'a' }")),
        ("string kind", arm("{ kind: string }")),
        ("union kind", arm("{ kind: 'a' | 'b' }")),
        ("boolean kind", arm("{ kind: true }")),
        ("enum kind", arm("{ kind: E.A }")),
        ("null", arm("null")),
        ("no kind", arm("{ n: 1 }")),
        ("no type", arm("{ kind }")),
        ("empty", arm("{}")),
        ("index signature", arm("{ kind: 'a'; [k: string]: unknown }")),
        ("method", arm("{ kind: 'a'; g(): void }")),
        ("kind twice", arm("{ kind: 'a'; kind: 'b' }")),
        ("mapped", arm("{ [K in 'kind']: 'a' }")),
        ("new arm reuses a kind", [S.to_string(), S_C.replace("\"c\"", "\"a\"")]),
        ("interface", [S, S_C].map(|_| "interface S { kind: 'a' | 'b' }\n".to_string())),
    ];
    for (name, [base, member]) in &table {
        silent_in_one(name, [base, member], &added);
    }
    // Not a union: TypeScript doesn't narrow it, so the switch was broken.
    let one = "export type S = { kind: \"a\"; n: number };\n";
    let added = on("s: S", "s.kind", "case 'a': return 1;", SATISFIES);
    silent_in_one("one arm", [one, S], &added);
}

#[test]
fn already_broken_or_not_new() {
    let user = |clauses: &str, default: &str| {
        let switch = on("s: S", "s.kind", clauses, default);
        format!("import {{ S }} from './a';\n{switch}")
    };
    let good = user(OLD, SATISFIES);
    let edited = format!("{good}\n{Z}");
    let lacks_b = user("case 'a': return 1;", SATISFIES);
    let has_c = user(&format!("{OLD}\ncase 'c': return 3;"), SATISFIES);
    let loose = user(OLD, "default: return 0;");
    let a: File = ("a.ts", [S, S_C, S]);
    let u: File = ("b.ts", ["", "", &good]);
    #[rustfmt::skip]
    let table: [(&str, [File; 2]); 9] = [
        ("one side did both", [a, ("b.ts", ["", &good, ""])]),
        ("old switch", [a, ("b.ts", [&good; 3])]),
        ("old switch in an edited file", [a, ("b.ts", [&good, &good, &edited])]),
        ("added incomplete", [a, ("b.ts", ["", "", &lacks_b])]),
        ("broken in the base", [a, ("b.ts", [&lacks_b, &lacks_b, &format!("{lacks_b}{Z}")])]),
        ("has the case", [a, ("b.ts", ["", "", &has_c])]),
        ("no member added", [("a.ts", [S; 3]), u]),
        ("both sides add it", [("a.ts", [S, S_C, S_C]), u]),
        ("old member", [("a.ts", [S_C; 3]), u]),
    ];
    for (name, files) in &table {
        assert_silent(name, files);
    }
    // The same files with a new check in an old switch: found.
    let files = [a, ("b.ts", [&*loose, &*loose, &*good])];
    let rest = format!("added {KIND_C}, {LACKS} (line 6)");
    assert_found("check added", &files, "b.ts", "S", &rest);
}

/// The type's file and a user of it that one side changes from `old` to `new`.
fn edited<'a>(old: &'a str, new: &'a str) -> [File<'a>; 2] {
    [("a.ts", [S, S_C, S]), ("b.ts", [old, old, new])]
}

/// The base already has a `never` check on the type, in a form that the check
/// can't read, so the side that adds the member is broken alone.
#[test]
fn already_checked_in_another_form() {
    let head = "import { S } from './a';\n";
    let user = |code: &str| format!("{head}{code}");
    let good = user(&on("s: S", "s.kind", OLD, SATISFIES));
    let with = |default: &str| user(&on("s: S", "s.kind", OLD, default));
    let imports = |names: &str, text: &str| format!("import {{ {names} }} from './n';\n{text}");
    let ifs = |last: &str| {
        user(&format!(
            "function f(s: S) {{\nif (s.kind === 'a') return 1;\nelse if (s.kind === 'b') return \
             2;\nelse {last}\n}}\n"
        ))
    };
    let method = |default: &str| {
        user(&format!(
            "class K {{\nassertNever(x: never): never {{ throw x; }}\nf(s: S) {{\nswitch \
             (s.kind) {{\n{OLD}\n{default}\n}}\n}}\n}}\n"
        ))
    };
    let late = "default: g(); s satisfies never;";
    let unchanged = with(late);
    let beside = format!(
        "{unchanged}{}",
        on("s: S", "s.kind", OLD, SATISFIES).replace("function f", "function h")
    );
    #[rustfmt::skip]
    let table = [
        ("reordered", with(late), with("default: s satisfies never; g();")),
        ("subscript", user(&on("s: S", "s['kind']", OLD, SATISFIES)), good.clone()),
        ("local", good.replace("switch (s.kind)", "const k = s.kind;\nswitch (k)"), good.clone()),
        ("if and satisfies", ifs("s satisfies never;"), good.clone()),
        ("if and a call", imports("assertNever", &ifs("assertNever(s);")), good.clone()),
        ("only a call", imports("assertNever", &ifs("assertNever(s);")),
         imports("assertNever", &good)),
        ("after the switch",
         user(&format!("function f(s: S) {{\nswitch (s.kind) {{\n{OLD}\n}}\nconst x: never = s;\n}}\n")),
         good.clone()),
        ("method", method("default: return this.assertNever(s);"), method(SATISFIES)),
        ("function not in the merge", imports("never", &with(CALL)), imports("never", &good)),
        ("function of another name", imports("absurd", &with("default: return absurd(s);")),
         imports("absurd", &good)),
        ("class", imports("Unreachable", &with("default: throw new Unreachable(s);")),
         imports("Unreachable", &good)),
        ("barrel", good.replace("./a", "./index"), good.clone()),
        ("beside an unchanged one", unchanged, beside),
    ];
    for (name, old, new) in &table {
        assert_silent(name, &edited(old, new));
    }
}

/// The base passes the value to a function that takes a `never`, of any name and
/// outside a `switch`, so the side that adds the member is broken alone.
#[test]
fn already_checked_by_a_call_anywhere() {
    let head = "import { S } from './a';\n";
    let helper = N.replace("function never", "function unreachable");
    let import = "import { unreachable } from './n';\n";
    let chain = |last: &str| {
        format!(
            "function f(s: S) {{\nif (s.kind === 'a') return 1;\nif (s.kind === 'b') return \
             2;\n{last}\n}}\n"
        )
    };
    let old = chain("return unreachable(s);");
    let new = on("s: S", "s.kind", OLD, SATISFIES);
    let beside = format!("{old}{}", new.replace("function f", "function h"));
    let kind = chain("return unreachable(s.kind);");
    #[rustfmt::skip]
    let table = [
        ("rewritten", old.clone(), new.clone()),
        ("statement", chain("unreachable(s);"), new.clone()),
        ("an unchanged one beside", old.clone(), beside),
        ("an unchanged switch beside", on("s: S", "s.kind", OLD, "default: return unreachable(s);"),
         format!("{}{}", on("s: S", "s.kind", OLD, "default: return unreachable(s);"),
                 new.replace("function f", "function h"))),
        ("in a class", format!("class K {{\n{}}}\n", old.replace("function ", "")),
         format!("class K {{\n{}}}\n", new.replace("function ", ""))),
    ];
    for (name, old, new) in &table {
        let same_file = |code: &str| format!("{head}{helper}{code}");
        assert_silent(name, &edited(&same_file(old), &same_file(new)));
        let imported = |code: &str| format!("{head}{import}{code}");
        let (old, new) = (imported(old), imported(new));
        let [a, b] = edited(&old, &new);
        assert_silent(name, &[a, b, ("n.ts", [&helper; 3])]);
        // `yonk check` doesn't pass an unchanged `n.ts`.
        assert_silent(name, &[a, b]);
    }
    // The import goes with the call, and no version of the base has a `never`.
    let (old_user, new_user) = (format!("{head}{import}{old}"), format!("{head}{new}"));
    assert_silent("import removed", &edited(&old_user, &new_user));
    // Other callees and arguments that can't be read.
    #[rustfmt::skip]
    let table = [
        ("namespace", format!("import * as n from './n';\n{}", chain("return n.unreachable(s);"))),
        ("this", format!("{};\n", chain("return this.unreachable(s);").trim_end())),
        ("arrow", format!("const unreachable = (x: never) => x;\n{old}")),
        ("class", format!("import {{ Bad }} from './n';\n{}", chain("throw new Bad(s);"))),
        ("property", format!("{import}{kind}")),
    ];
    for (name, old) in &table {
        let new = format!("{head}{new}");
        assert_silent(name, &edited(&format!("{head}{old}"), &new));
    }
}

/// A side that only moves a complete switch to another file adds no check.
#[test]
fn switch_moved_to_another_file() {
    let head = "import { S } from './a';\n";
    let switch = on("s: S", "s.kind", OLD, SATISFIES);
    let (old, rest) = (format!("{head}{switch}{Z}"), Z);
    let new = format!("{head}export {switch}");
    let a: File = ("a.ts", [S, S_C, S]);
    let files = [a, ("b.ts", [&old, &old, rest]), ("c.ts", ["", "", &new])];
    assert_silent("moved", &files);
    // Another switch in the new file is found.
    let other = switch.replace("function f", "function h");
    let new = format!("{head}{other}");
    let files = [a, ("b.ts", [&old, &old, rest]), ("c.ts", ["", "", &new])];
    let rest = format!("added {KIND_C}, {LACKS} (line 6)");
    assert_found("another", &files, "c.ts", "S", &rest);
}

/// Code of the base that is no `never` check on the type hides nothing.
#[test]
fn still_reported_beside() {
    let head = "import { S } from './a';\nimport { T } from './t';\n";
    let new = on("s: S", "s.kind", OLD, SATISFIES);
    let other = |ty: &str, default: &str| {
        let switch = on(&format!("s: {ty}"), "s.kind", OLD, default);
        format!("{head}{}", switch.replace("function f", "function h"))
    };
    let plain = other("S", "default: return String(s);");
    let error = other("S", "default: throw new Error(s);");
    let on_t = other("T", "default: g(); s satisfies never;");
    let loose = |default: &str| format!("{head}{}", on("s: S", "s.kind", OLD, default));
    let plain_call = format!(
        "{head}function log(x: S) {{}}\nfunction g(q: S) {{ if (q.kind === 'a') log(q); }}\nfunction \
         f(s: S) {{\n"
    );
    let first_call = format!("{head}import {{ log }} from './n';\nfunction f(s: S) {{\nlog(s);\n");
    let method = new.replace("function ", "");
    let class = |added: &str| {
        format!(
            "{head}class K {{\ng(s: S) {{\nif (s.kind === 'a') return this.n(s);\n}}\n{added}}}\n"
        )
    };
    #[rustfmt::skip]
    let table = [
        ("no check", loose("default: return 0;"), format!("{head}{new}"), 7),
        ("a global", loose("default: return String(s);"), format!("{head}{new}"), 7),
        ("a global beside", plain.clone(), format!("{plain}{new}"), 14),
        ("an error beside", error.clone(), format!("{error}{new}"), 14),
        ("another type", on_t.clone(), format!("{on_t}{new}"), 14),
        ("a readable function", format!("{plain_call}return 0;\n}}\n"),
         format!("{plain_call}{}\n", &new[new.find("switch").unwrap()..]), 9),
        ("a call before any test", format!("{first_call}return 0;\n}}\n"),
         format!("{first_call}return 0;\n}}\n{}", new.replace("function f", "function h")), 12),
        ("another method", class(""), class(&method), 11),
    ];
    for (name, old, new, line) in &table {
        let rest = format!("added {KIND_C}, {LACKS} (line {line})");
        assert_found(name, &edited(old, new), "b.ts", "S", &rest);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type S = { kind: 'a' } | { kind: 'b' };\nfunction f(s: S) { switch (s.kind) { case 'a': return; case 'b': return; default: s satisfies never } }\n",
        "type S = { kind: 'a' } | { kind: 'b' } | { kind: 'c' };\nfunction f(s: S) { switch (s.) { case 'a': return; default: s satisfies } }\n",
        "type S = { kind: } | { : 'b' } | {\nfunction f(s: S) { switch (s.kind) { default: satisfies never } }\n",
        "type S = | { kind } | { 'kind': '' };\nfunction f(s: S) { switch (.kind) { default: return satisfies } }\n",
        "type S = { é: 'é' } | { é: 'ü' };\nfunction f(é: S) { switch (é.é) { case 'é': return; case 'ü': return; default: é satisfies never } }\n",
        "type S = {} | {};\nfunction f(s: S) { switch (s.kind) { case 'a': [, s = ] = ; ++; default: throw s satisfies never } }\n",
        "type S = { kind: 'a' } | { kind: 'b' };\nsatisfies never; const : never = ; assertNever(; é.assertNever(é); new Never(\n",
        "s satisfies never;\nconst é: never = s;\nassertNever(s);\nnew Never;\nthis.never`${s}`;\nswitch (s) { default: g(s); new G(s) }\n",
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
