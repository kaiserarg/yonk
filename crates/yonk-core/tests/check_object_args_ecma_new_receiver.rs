//! A TypeScript call `new S().run({ a: 1 })` one side adds whose object argument
//! lacks a key the other side made required (bead yonk-1lp83.348). Every case
//! runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the
/// parameter (`x`) and the version of the side that adds a call (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The bead's class.
const S: &str = "export class S {
  run(o: { a: number }): number {
    return o.a;
  }
}
";
const S_B: &str = "export class S {
  run(o: { a: number; b: number }): number {
    return o.a + o.b;
  }
}
";
const U: &str = "import { S } from './a';

export type Z = S;
";
const U_CALL: &str = "import { S } from './a';

export type Z = S;

export const n = new S().run({ a: 1 });
";

/// The findings, with `x` as ours and then as theirs.
fn both_orders(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<[String; 4]> = files
            .iter()
            .map(|&(path, base, x, y)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (x, y),
                    MergeSide::Theirs => (y, x),
                };
                let merged = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merged.is_clean(), "{name}: {}", merged.text);
                let all = [base.into(), ours.into(), theirs.into(), merged.text];
                for text in &all {
                    let parsed = parse_entities(Language::Tsx, text);
                    assert!(parsed.is_ok(), "{name} {path}: {parsed:?}\n{text}");
                }
                all
            })
            .collect();
        let paths: Vec<&str> = files.iter().map(|f| f.0).collect();
        (side, run(&paths, &texts))
    })
}

fn run(paths: &[&str], texts: &[[String; 4]]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = paths
        .iter()
        .zip(texts)
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    // The advice to review an entity both sides edited is not a break.
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Exactly one finding, on `path` about `symbol`, with `message` (X and Y are
/// the sides).
fn assert_symbol(name: &str, files: &[File], path: &str, symbol: &str, message: &str) {
    for (side, found) in both_orders(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = message.replacen('X', x, 1).replacen('Y', y, 1);
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        let f = &found[0];
        assert_eq!(f.message, want, "{name}");
        // Any kind but `BothEdited` makes `yonk check` exit 2.
        assert_eq!(f.kind, FindingKind::MissingField, "{name}");
        assert_eq!(f.side, Some(side), "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!(f.symbol, symbol, "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (_, found) in both_orders(name, files) {
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect();
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// The message about the call `quoted`.
fn needs_b(quoted: &str) -> String {
    format!("X made `b` a required key of the argument of `S.run`, but Y added `{quoted}`")
}

/// The same with `b` as a second required key.
fn with_b(text: &str) -> String {
    let out = text.replacen("{ a: number }", "{ a: number; b: number }", 1);
    assert_ne!(out, text);
    out
}

/// A user of class `S` that ends with `code`.
fn s_user(code: &str) -> String {
    format!("import {{ S }} from './a';\n{code}\n")
}

/// The class `S` with `members` before `run`.
fn class(members: &str) -> String {
    S.replace("  run", &format!("  {members}\n  run"))
}

/// x adds `b` to the class `base`, and y adds the file `user`.
fn assert_new(name: &str, base: &str, user: &str, quoted: &str) {
    let files = [("a.ts", base, &*with_b(base), base), ("b.ts", "", "", user)];
    assert_symbol(name, &files, "b.ts", "S.run", &needs_b(quoted));
}

fn assert_silent_user(name: &str, base: &str, user: &str) {
    let files = [("a.ts", base, &*with_b(base), base), ("b.ts", "", "", user)];
    assert_silent(name, &files);
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [("a.ts", S, S_B, S), ("b.ts", U, U, U_CALL)];
    let want = needs_b("new S().run({ a: 1 })");
    assert_symbol("ts-object-args-new", &files, "b.ts", "S.run", &want);
}

#[test]
fn call_forms() {
    let long = "a: 1111111111111111111111111111, c: 'ccccccccccccccccccccccccccc'";
    for (name, code, quoted) in [
        ("a statement", "new S().run({ a: 1 });".to_string(), "new S().run({ a: 1 })"),
        ("parentheses", "(new S()).run({ a: 1 });".into(), "(new S()).run({ a: 1 })"),
        ("no list", "(new S).run({ a: 1 });".into(), "(new S).run({ a: 1 })"),
        ("non-null", "new S()!.run({ a: 1 });".into(), "new S()!.run({ a: 1 })"),
        ("an argument", "new S(1).run({ a: 1 });".into(), "new S(1).run({ a: 1 })"),
        ("long", format!("new S().run({{ {long} }});"), "new S().run({ .. })"),
        (
            "long, on two lines",
            format!("new S(1, 2)\n  .run({{ {long} }});"),
            "new S(..).run({ .. })",
        ),
        (
            "in a function",
            "export function g() {\n  return new S().run({ a: 1 });\n}".into(),
            "new S().run({ a: 1 })",
        ),
        (
            "beside another receiver",
            "export const g = (o: any) => o.run({ a: 2 });\nnew S().run({ a: 1 });".into(),
            "new S().run({ a: 1 })",
        ),
    ] {
        assert_new(name, S, &s_user(&code), quoted);
    }
}

#[test]
fn class_and_import_forms() {
    let call = "new S().run({ a: 1 })";
    let user = s_user(&format!("{call};"));
    for (name, members) in [
        ("a constructor", "constructor() {}"),
        ("a public constructor", "public constructor() {}"),
        ("another private member", "private k = 1;\n  private stop() {}"),
    ] {
        assert_new(name, &class(members), &user, call);
    }
    let generic = S.replace("class S", "class S<T>");
    let code = s_user("new S<number>().run({ a: 1 });");
    assert_new("generic", &generic, &code, "new S<number>().run({ a: 1 })");
    let alias = "import { S as T } from './a';\nnew T().run({ a: 1 });\n";
    assert_new("an alias", S, alias, "new T().run({ a: 1 })");
    let default = S.replace("export class", "export default class");
    let import = "import T from './a';\nnew T().run({ a: 1 });\n";
    assert_new("a default import", &default, import, "new T().run({ a: 1 })");
    // In the file of the class.
    let base = format!("{S}\nexport const one = 1;\nexport const two = 2;\n");
    let y = format!("{base}export const n = {call};\n");
    let files = [("a.ts", &*base, &*with_b(&base), &*y)];
    assert_symbol("home", &files, "a.ts", "S.run", &needs_b(call));
}

#[test]
fn arguments_and_keys_that_may_be_right_are_silent() {
    for (name, argument) in [
        ("a spread", "{ a: 1, ...{ b: 2 } }"),
        ("passed", "{ a: 1, b: 2 }"),
        ("a variable", "o"),
        ("a cast", "{ a: 1 } as any"),
        ("a spread before", "...o, { a: 1 }"),
    ] {
        assert_silent_user(name, S, &U_CALL.replace("{ a: 1 }", argument));
    }
    for (name, base, x) in [
        ("optional", "o: { a: number }", "o: { a: number; b?: number }"),
        ("a default", "{ a }: { a: number }", "{ a, b = 1 }: { a: number; b: number }"),
    ] {
        let [base, x] = [base, x].map(|p| S.replace("o: { a: number }", p));
        assert_silent(name, &[("a.ts", &*base, &*x, &*base), ("b.ts", U, U, U_CALL)]);
    }
}

#[test]
fn classes_that_may_mean_something_else_are_silent() {
    for (name, base) in [
        ("overloads", class("run(o: { a: number }): number;\n  run(o: any): number;")),
        ("an overload before", class("run(o: string): number;")),
        ("a base class", S.replace("class S", "class S extends B")),
        ("abstract", S.replace("class S", "abstract class S")),
        ("a private constructor", class("private constructor() {}")),
        ("a protected constructor", class("protected constructor() {}")),
        ("private on its own line", class("private\n  constructor() {}")),
        ("a quoted constructor", class("private 'constructor'() {}")),
        ("a merged interface", format!("{S}export interface S {{ run(o: any): number }}\n")),
    ] {
        assert_silent_user(name, &base, U_CALL);
    }
    // One side hides the constructor: only the check for that reports it.
    let x = with_b(&class("private constructor() {}"));
    let files = [("a.ts", S, &*x, S), ("b.ts", U, U, U_CALL)];
    let want = "X made the constructor of `S` private, but Y added `new S()`";
    assert_symbol("x hides it", &files, "b.ts", "S", want);
}

#[test]
fn receivers_that_may_be_something_else_are_silent() {
    for (name, code) in [
        ("a cast", "(new S() as any).run({ a: 1 });"),
        ("a parameter", "export const g = (S: any) => new S().run({ a: 1 });"),
        (
            "a local class",
            "export function g() {\n  class S { run(o: any) {} }\n  new S().run({ a: 1 });\n}",
        ),
        ("a type parameter", "export function g<S>() {\n  new S().run({ a: 1 });\n}"),
        ("another class", "new T().run({ a: 1 });"),
        ("a member", "new S.T().run({ a: 1 });"),
        ("a namespace", "new ns.S().run({ a: 1 });"),
        ("a member of it", "new S().t.run({ a: 1 });"),
        ("another method", "new S().stop({ a: 1 });"),
        ("type arguments", "new S().run<number>({ a: 1 });"),
        ("a call", "S().run({ a: 1 });"),
        ("ignored", "// @ts-ignore\nnew S().run({ a: 1 });"),
        ("a variable", "const s = new S();\ns.run({ a: 1 });"),
    ] {
        assert_silent_user(name, S, &s_user(code));
    }
    for (name, import) in [
        ("a type import", "import type { S } from './a';"),
        ("a type specifier", "import { type S } from './a';"),
        ("another module", "import { S } from './c';"),
        ("a package", "import { S } from 'a';"),
        ("another name", "import { T as S } from './a';"),
        ("a namespace", "import * as S from './a';"),
        ("no import", "declare const S: any;"),
    ] {
        let user = U_CALL.replace("import { S } from './a';", import);
        assert_silent_user(name, S, &user);
    }
}

#[test]
fn calls_the_merge_did_not_break_are_silent() {
    let more = &*format!("{U_CALL}export const more = 1;\n");
    for (name, files) in [
        ("one side", [("a.ts", S, S_B, S), ("b.ts", U, U_CALL, U)]),
        ("both signatures", [("a.ts", S, S_B, S_B), ("b.ts", U, U, U_CALL)]),
        ("broken in base", [("a.ts", S_B, S_B, S_B), ("b.ts", U, U, U_CALL)]),
        ("an old call", [("a.ts", S, S_B, S), ("b.ts", U_CALL, U_CALL, more)]),
    ] {
        assert_silent(name, &files);
    }
    let files = [
        ("a.ts", S, S_B, S),
        ("old.ts", U_CALL, U_CALL, U_CALL),
        ("b.ts", U, U, U_CALL),
    ];
    assert_silent("x has a broken call", &files);
    // The old call may have been broken before y rewrote it.
    let old = s_user("export const g = (s: any) => s.run({ a: 1 });");
    let new = old.replace("s.run", "new S().run");
    let files = [("a.ts", S, S_B, S), ("b.ts", &*old, &*old, &*new)];
    assert_silent("rewritten", &files);
}

#[test]
fn broken_texts_give_no_finding() {
    let paths = ["a.ts", "b.ts"];
    let base = class("constructor() {} // é");
    let x = with_b(&base);
    let home = [&*base, &*x, &*base, &*x].map(String::from);
    let user = U_CALL.replace("export type", "// é\nexport type");
    let own = |home: &[String; 4], merged: &str| {
        let caller = [U, U, &*user, merged].map(String::from);
        run(&paths, &[home.clone(), caller])
            .iter()
            .any(|f| f.message.contains("required key"))
    };
    assert!(own(&home, &user));
    for v in 0..4 {
        // Every prefix that lacks more than the end of the last line.
        for (end, _) in home[v].trim_end().char_indices() {
            let mut broken = home.clone();
            broken[v].truncate(end);
            assert!(!own(&broken, &user), "home {v} {end}");
        }
    }
    let whole = user.find("{ a: 1 })").unwrap() + "{ a: 1 })".len();
    for (end, _) in user.char_indices() {
        assert!(!own(&home, &user[..end]) || end >= whole, "{end}");
    }
}
