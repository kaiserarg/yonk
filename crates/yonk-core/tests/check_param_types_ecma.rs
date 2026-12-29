//! A TypeScript call one side adds with a literal of a parameter's old type,
//! which the other side changed (bead yonk-1lp83.256). Every case runs in both
//! side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the
/// parameter (`x`) and the version of the side that adds a call (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const F: &str = "export function f(n: string): string {
  return n;
}
";
const F_NUMBER: &str = "export function f(n: number): number {
  return n;
}
";
const NO_USE: &str = "export const u = 0;\n";
const USE: &str = "import { f } from './a.js';
export const v = f('x');
";
const TO_NUMBER: &str =
    "X changed parameter 1 of `f` from `string` to `number`, but Y added `f('x')`";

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
                    let parsed = parse_entities(Language::TypeScript, text);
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

/// Exactly one finding, on `path`, with `message` (X and Y are the sides).
fn assert_reported(name: &str, files: &[File], path: &str, message: &str) {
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
        assert_eq!(f.symbol, "f", "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (_, found) in both_orders(name, files) {
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `a.ts` changed by x, and `u.ts` by y.
fn added<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.ts", base, x, base), ("u.ts", NO_USE, NO_USE, user)]
}

/// A caller of `f` that ends with `code`.
fn user(code: &str) -> String {
    format!("import {{ f }} from './a';\n\n{code}\n")
}

/// A function `f` with these parameters.
fn takes(parameters: &str) -> String {
    format!("export function f({parameters}) {{\n  return 1;\n}}\n")
}

/// One finding for `code` after the only parameter went from `old` to `new`.
fn assert_change(old: &str, new: &str, code: &str) {
    let (base, x) = (takes(&format!("p: {old}")), takes(&format!("p: {new}")));
    let want =
        format!("X changed parameter 1 of `f` from `{old}` to `{new}`, but Y added `{code}`");
    let name = format!("{old} to {new}: {code}");
    assert_reported(&name, &added(&base, &x, &user(&format!("{code};"))), "u.ts", &want);
}

/// No finding for `code` after the only parameter went from `old` to `new`.
fn assert_no_change(old: &str, new: &str, code: &str) {
    let (base, x) = (takes(&format!("p: {old}")), takes(&format!("p: {new}")));
    let name = format!("{old} to {new}: {code}");
    assert_silent(&name, &added(&base, &x, &user(code)));
}

#[test]
fn the_beads_cases_are_reported() {
    assert_reported("ts-param-type", &added(F, F_NUMBER, USE), "u.ts", TO_NUMBER);
    let base = "export function f(n: string): number {\n  return n.length;\n}\n";
    let x = "export function f(o: { n: string }): number {\n  return o.n.length;\n}\n";
    let want = TO_NUMBER.replace("`number`", "`{ n: string }`");
    assert_reported("ts-param-object", &added(base, x, USE), "u.ts", &want);
}

#[test]
fn signature_forms() {
    for (name, base) in [
        ("arrow", "export const f = (n: string) => 1;\n"),
        ("async arrow", "export const f = async (n: string) => {\n  return 1;\n};\n"),
        ("function expression", "export const f = function (n: string) {\n  return 1;\n};\n"),
        ("export clause", "function f(n: string) {\n  return 1;\n}\n\nexport { f };\n"),
        ("optional", "export function f(n?: string) {\n  return 1;\n}\n"),
        ("default", "export function f(n: string = g()) {\n  return 1;\n}\n"),
        ("this", "export function f(this: void, /* n */ n: string) {\n  return 1;\n}\n"),
        ("before a rest", "export function f(n: string, ...r: any[]) {\n  return 1;\n}\n"),
    ] {
        let x = base.replace("n: string", "n: number").replace("n?: string", "n?: number");
        assert_reported(name, &added(base, &x, USE), "u.ts", TO_NUMBER);
    }
}

#[test]
fn types_and_literals() {
    for (old, new, code) in [
        ("string | null", "string", "f(null)"),
        ("string | null", "{ a: number }", "f(null)"),
        ("(string | number) | undefined", "number", "f('x')"),
        ("string[]", "string", "f(['x'])"),
        ("string[]", "{ a: string }", "f(['x'])"),
        ("{ a: number }", "string", "f({ a: 1 })"),
        ("{ a: number; b?: number }", "string", "f({ a: 1 })"),
        ("number", "string", "f(-1)"),
        ("number", "string", "f(+1.5)"),
        ("number", "{ a: number }", "f(1)"),
        ("boolean", "string", "f(true)"),
        ("boolean", "number | null", "f(false)"),
        ("string", "{ a: number; [k: string]: number }", "f('x')"),
        ("string", "{ length: number; a: number }", "f('x')"),
        ("string", "number", "f(('x'))"),
        ("string", "number", "f(/* c */ 'x')"),
    ] {
        assert_change(old, new, code);
    }
}

#[test]
fn call_forms() {
    let long = "f('xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx')";
    for (name, text, quoted) in [
        ("several lines", user("f(\n  'x',\n);"), "f( 'x', )"),
        ("template", user("f(`x`);"), "f(..)"),
        ("long", user(long), "f(..)"),
        ("aliased", "import { f as g } from './a';\n\ng('x');\n".into(), "g('x')"),
        ("two calls", user("f('x');\nf('y');"), "f('x')"),
        (
            "beside harmless uses",
            user("export const all = [f, { f }];\ntype R = ReturnType<typeof f>;\nf('x');"),
            "f('x')",
        ),
    ] {
        let want = TO_NUMBER.replace("f('x')", quoted);
        assert_reported(name, &added(F, F_NUMBER, &text), "u.ts", &want);
    }
}

#[test]
fn a_long_type_is_not_quoted() {
    let new = format!("{{ {}: number }}", "k".repeat(60));
    let want = TO_NUMBER.replace("`number`", "another type");
    let x = takes(&format!("n: {new}"));
    assert_reported("long", &added(&takes("n: string"), &x, USE), "u.ts", &want);
}

#[test]
fn a_second_parameter_is_reported() {
    let (base, x) = (takes("a: number, n: string"), takes("a: number, n: number"));
    let want = "X changed parameter 2 of `f` from `string` to `number`, but Y added `f(1, 'x')`";
    assert_reported("second", &added(&base, &x, &user("f(1, 'x');")), "u.ts", want);
    let spread = user("declare const a: [number];\nf(...a, 'x');");
    assert_silent("spread before", &added(&base, &x, &spread));
}

#[test]
fn a_call_in_the_home_file_is_reported() {
    let base = format!("{F}\nexport const one = 1;\nexport const two = 2;\n");
    let x = base.replace(F, F_NUMBER);
    let y = format!("{base}export const v = f('x');\n");
    assert_reported("home", &[("a.ts", &base, &x, &y)], "a.ts", TO_NUMBER);
}

#[test]
fn a_javascript_caller_is_silent() {
    assert_silent("js", &[("a.ts", F, F_NUMBER, F), ("u.js", NO_USE, NO_USE, USE)]);
}

#[test]
fn overloads_are_silent() {
    let base = "export function f(n: string): void;\nexport function f(n: string): void {}\n";
    let x = base.replace("n: string): void {", "n: number): void {");
    assert_silent("overloads", &added(base, &x, USE));
    assert_silent("both", &added(base, &base.replace("string", "number"), USE));
}

#[test]
fn a_generic_function_is_silent() {
    let (base, x) = (F.replace("f(", "f<T>("), F_NUMBER.replace("f(", "f<T>("));
    assert_silent("generic", &added(&base, &x, USE));
    assert_silent("made generic", &added(F, &x, USE));
}

#[test]
fn a_named_type_is_silent() {
    assert_no_change("string", "Name", "f('x');");
    assert_no_change("Name", "number", "f('x');");
    assert_no_change("string", "number | Name", "f('x');");
}

#[test]
fn any_is_silent() {
    assert_no_change("string", "any", "f('x');");
    assert_no_change("any", "number", "f('x');");
}

#[test]
fn unknown_is_silent() {
    assert_no_change("string", "unknown", "f('x');");
    assert_no_change("unknown", "number", "f('x');");
}

#[test]
fn a_file_with_ts_ignore_is_silent() {
    assert_no_change("string", "number", "// @ts-ignore\nf('x');");
}

#[test]
fn a_file_with_ts_expect_error_is_silent() {
    assert_no_change("string", "number", "// @ts-expect-error\nf('x');");
}

#[test]
fn a_file_with_ts_nocheck_is_silent() {
    let text = format!("// @ts-nocheck\n{USE}");
    assert_silent("nocheck", &added(F, F_NUMBER, &text));
}

#[test]
fn unclear_types_are_silent() {
    for (old, new, code) in [
        ("string", "string | number", "f('x');"),
        ("string", "'x' | 'y'", "f('x');"),
        ("string", "'x' | number", "f('x');"),
        ("string", "string[]", "f('x');"),
        ("string", "{ a: number } | string", "f('x');"),
        ("string", "object", "f('x');"),
        ("string", "`${number}`", "f('x');"),
        ("string", "{ length: number }", "f('x');"),
        ("string", "{ trimLeft(): string; big(): string }", "f('x');"),
        ("string", "{}", "f('x');"),
        ("string", "{ a?: number }", "f('x');"),
        ("string", "{ [k: string]: number }", "f('x');"),
        ("string", "{ 0: string }", "f('x');"),
        ("number", "{ toFixed(): string }", "f(1);"),
        ("string[]", "{ length: number }", "f(['x']);"),
        ("string[]", "number[]", "f(['x']);"),
        ("{ a: number }", "{ a: string }", "f({ a: 1 });"),
        ("{ a: number }", "string", "declare const o: { a: number };\nf({ ...o });"),
        ("{ [k: string]: number }", "string", "f({ a: 1 });"),
    ] {
        assert_no_change(old, new, code);
    }
}

#[test]
fn unclear_arguments_are_silent() {
    for code in [
        "f('x' as any);",
        "f(<any>'x');",
        "f('x'!);",
        "const x = 'x';\nf(x);",
        "f('x' + 'y');",
        "declare const a: [string];\nf(...a);",
        "f<string>('x');",
        "f('x', 1);",
        "f();",
        "f`x`;",
        "declare const o: any;\no.f('x');",
        "// f('x')",
    ] {
        assert_no_change("string", "number", code);
    }
    assert_no_change("string | null", "string", "f(null!);");
    for code in ["f(1n);", "f(-1n);", "f(~1);"] {
        assert_no_change("number", "string", code);
    }
}

#[test]
fn a_name_with_another_meaning_is_silent() {
    for code in [
        "const g = (f: any) => f('x');",
        "const g = (h: any) => h;\ng(f => f('x'));",
        "function g({ f }: any) { f('x'); }",
        "function g(h: any) { const f = h; f('x'); }",
        "function g() { function f(o: any) {} f('x'); }",
        "try {} catch (f) { f('x'); }",
        "f = g;\nf('x');",
        "for (const f of []) f('x');",
        "declare module './a' {\n  export function f(n: string): string;\n}\nf('x');",
    ] {
        assert_no_change("string", "number", code);
    }
}

#[test]
fn other_functions_are_silent() {
    for (name, base) in [
        ("annotated const", "export const f: any = (n: string) => 1;\n"),
        ("let", "export let f = (n: string) => 1;\n"),
        ("not exported", "function f(n: string) {\n  return 1;\n}\n"),
        ("generator", "export function* f(n: string) {\n  yield 1;\n}\n"),
        ("rest", "export function f(...n: string[]) {\n  return 1;\n}\n"),
    ] {
        let x = base.replace("n: string", "n: number");
        assert_silent(name, &added(base, &x, USE));
    }
    let more = takes("n: number, m?: number");
    assert_silent("parameter count", &added(&takes("n: string"), &more, USE));
}

#[test]
fn unclear_imports_are_silent() {
    for import in [
        "import { f } from 'a';",
        "import f from './a';",
        "import * as f from './a';",
        "import { f } from './b';",
        "import type { f } from './a';",
        "import { g as f } from './a';",
    ] {
        let text = format!("{import}\n\nf('x');\n");
        assert_silent(import, &added(F, F_NUMBER, &text));
    }
    let two = [
        ("a.ts", F, F_NUMBER, F),
        ("a/index.ts", "", "", F),
        ("u.ts", NO_USE, NO_USE, &user("f('x');")),
    ];
    assert_silent("two homes", &two);
}

#[test]
fn breaks_the_merge_did_not_cause_are_silent() {
    let u = |x, y| ("u.ts", NO_USE, x, y);
    assert_silent("one side", &[("a.ts", F, F_NUMBER, F), u(USE, NO_USE)]);
    assert_silent("both types", &[("a.ts", F, F_NUMBER, F_NUMBER), u(NO_USE, USE)]);
    assert_silent("broken in base", &[("a.ts", F_NUMBER, F_NUMBER, F_NUMBER), u(NO_USE, USE)]);
    assert_silent("x left it broken", &[("a.ts", F, F_NUMBER, F), ("u.ts", USE, USE, USE)]);
    let another = [
        ("a.ts", F, F_NUMBER, F),
        ("b.ts", USE, USE, USE),
        u(NO_USE, USE),
    ];
    assert_silent("x broke another call", &another);
    // It never fitted.
    assert_no_change("string", "number", "f(true);");
}

#[test]
fn a_type_change_the_merge_dropped_is_silent() {
    let home = [F, F_NUMBER, F, F].map(String::from);
    let caller = [NO_USE, NO_USE, USE, USE].map(String::from);
    let found = run(&["a.ts", "u.ts"], &[home, caller]);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_long_union_is_read() {
    let long = vec!["number"; 5000].join(" | ");
    let x = takes(&format!("n: {long}"));
    let want = TO_NUMBER.replace("`number`", "another type");
    // One side order: the texts are large.
    let base = takes("n: string");
    let home = [base.clone(), x.clone(), base, x];
    let caller = [NO_USE, NO_USE, USE, USE].map(String::from);
    let found = run(&["a.ts", "u.ts"], &[home, caller]);
    let want = want.replacen('X', "ours", 1).replacen('Y', "theirs", 1);
    assert!(found.iter().any(|f| f.message == want), "{found:?}");
}

#[test]
fn texts_that_do_not_parse_give_no_finding() {
    let home = [F, F_NUMBER, F, F_NUMBER].map(String::from);
    let caller = [NO_USE, NO_USE, USE, USE].map(String::from);
    let own = |home: &[String; 4], caller: &[String; 4]| {
        run(&["a.ts", "u.ts"], &[home.clone(), caller.clone()])
            .iter()
            .any(|f| f.message.contains("changed parameter"))
    };
    assert!(own(&home, &caller));
    for v in 0..4 {
        for text in ["", "export function f(n: str", "export const f = (", "<<<"] {
            let mut broken = home.clone();
            broken[v] = text.into();
            assert!(!own(&broken, &caller), "home {v} {text:?}");
        }
    }
    // Every prefix of the caller: no panic, and only a whole call is reported.
    let text = user("export const é = 'ñ';\nf('x');");
    let whole = text.find("f('x')").unwrap() + "f('x')".len();
    for (end, _) in text.char_indices() {
        let caller = [NO_USE, NO_USE, &text, &text[..end]].map(String::from);
        assert!(!own(&home, &caller) || end >= whole, "{end}");
    }
}
