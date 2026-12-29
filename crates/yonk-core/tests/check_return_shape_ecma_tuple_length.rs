//! A destructuring that one side adds, after the other side made the function
//! return a shorter tuple (bead yonk-1lp83.325). Every case runs in both side
//! orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the function
/// (`x`) and the version of the side that adds a use (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const TWO: &str = "export function f(): [number, string] {\n  return [1, 'a'];\n}\n";
const ONE: &str = "export function f(): [number] {\n  return [1];\n}\n";
const TWO_CONST: &str = "export function f() {\n  return [1, 'a'] as const;\n}\n";
const ONE_CONST: &str = "export function f() {\n  return [1] as const;\n}\n";
const OLD_USER: &str = "export const z = 0;\n";
const USE: &str = "export const [n, s] = f();";
const SHORTER: &str =
    "X made `f` return a tuple of length 1 instead of 2, but Y added `const [n, s] = f()`";

fn language(path: &str) -> Language {
    match path.rsplit('.').next() {
        Some("js") => Language::JavaScript,
        Some("tsx") => Language::Tsx,
        _ => Language::TypeScript,
    }
}

/// Base, ours, theirs and the merge of each file, with `x` as `side`.
fn texts(name: &str, files: &[File], side: MergeSide) -> Vec<[String; 4]> {
    files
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
                let parsed = parse_entities(language(path), text);
                assert!(parsed.is_ok(), "{name} {path}: {parsed:?}\n{text}");
            }
            all
        })
        .collect()
}

fn versions<'a>(files: &[File<'a>], texts: &'a [[String; 4]]) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .zip(texts)
        .map(|(file, [base, ours, theirs, merged])| FileVersions {
            path: file.0,
            base,
            ours,
            theirs,
            merged,
        })
        .collect()
}

/// The findings, with `x` as ours and then as theirs, without the advice to
/// review an entity both sides edited, which is not a break.
fn both_orders(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let mut found = check_merge(&versions(files, &texts(name, files, side)));
        found.retain(|f| f.kind != FindingKind::BothEdited);
        (side, found)
    })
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
        assert!(message.contains(&format!("`{}`", f.symbol)), "{name}");
    }
}

/// Nothing from this check.
fn assert_silent(name: &str, files: &[File]) {
    for (_, found) in both_orders(name, files) {
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect();
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `OLD_USER` with an import of `f` and `code` added.
fn user(code: &str) -> String {
    format!("import {{ f }} from './a';\n\n{code}\n\n{OLD_USER}")
}

/// `a.ts` changed by x, and `b.ts` by y, from `OLD_USER` to `user`.
fn split<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.ts", base, x, base), ("b.ts", OLD_USER, OLD_USER, user)]
}

/// A function with the return type `result`.
fn typed(result: &str) -> String {
    format!("export function f(): {result} {{\n  return make();\n}}\n")
}

/// A function that returns the expression `result`.
fn returns(result: &str) -> String {
    format!("export function f() {{\n  return {result};\n}}\n")
}

#[test]
fn the_cases_of_the_bead() {
    let using = user(USE);
    for (name, base, x) in [
        ("ts-tuple-destr", TWO, ONE),
        ("ts-tuple-return-lit", TWO_CONST, ONE_CONST),
    ] {
        assert_reported(name, &split(base, x, &using), "b.ts", SHORTER);
    }
}

/// This was a silent row of `check_return_shape_ecma.rs`.
#[test]
fn a_hook_that_lost_its_setter() {
    let base = "export function useK(): [number, () => void] { return [1, () => {}] }\n";
    let x = "export function useK(): [number] { return [1] }\n";
    let old = "import { useK } from \"./a\"\nexport const z = useK\n";
    let new =
        format!("{old}export function u() {{ const [n, set] = useK(); set(); return n }}\n");
    let message = "X made `useK` return a tuple of length 1 instead of 2, but Y added `const [n, set] = useK()`";
    let files = [("a.ts", base, x, base), ("b.ts", old, old, new.as_str())];
    assert_reported("useK", &files, "b.ts", message);
}

#[test]
fn forms_of_the_function() {
    let using = user(USE);
    let types = |a: &str, b: &str| (typed(a), typed(b));
    let values = |a: &str, b: &str| (returns(a), returns(b));
    for (base, x) in [
        types("readonly [number, string]", "readonly [number]"),
        types("[a: number, b: string]", "[a: number]"),
        types("[number, string?]", "[number]"),
        types("[a: number, b?: string]", "[a: number]"),
        types("[number, string /* , c */,]", "[number, /* b */]"),
        types("[[number, string], string]", "[[number, string]]"),
        values("([1, 'a'] as const)", "([1] as const)"),
        values("([1, 'a']) as const", "([1]) as const"),
        values("[1, 'a',] as const", "[1, /* , */] as const"),
        (TWO.into(), ONE_CONST.into()),
        (
            "export const f = () => [1, 'a'] as const;\n".into(),
            "export const f = () => [1] as const;\n".into(),
        ),
        (
            "export const f = (): [number, string] => make();\n".into(),
            "export const f = (): [number] => make();\n".into(),
        ),
    ] {
        assert_reported(&x, &split(&base, &x, &using), "b.ts", SHORTER);
    }
    let message = SHORTER.replace("length 1", "length 0");
    for (base, x) in [types("[number, string]", "[]"), values("[1, 2] as const", "[] as const")] {
        assert_reported(&x, &split(&base, &x, &using), "b.ts", &message);
    }
}

#[test]
fn an_async_function_is_awaited() {
    let base = TWO_CONST.replace("function", "async function");
    let x = ONE_CONST.replace("function", "async function");
    let using = user("export const [n, s] = await f();");
    let message = SHORTER.replace("= f()", "= await f()");
    assert_reported("await", &split(&base, &x, &using), "b.ts", &message);
    assert_silent("no await", &split(&base, &x, &user(USE)));
}

#[test]
fn forms_of_the_use() {
    let long = "const [a_rather_long_name_for_n, another_rather_long_name_for_s] = f()";
    let same = |code: &'static str| (code, code);
    for (code, quoted) in [
        same("const [, s] = f()"),
        same("const [n, [s]] = f()"),
        same("const [n, { length }] = f()"),
        same("const [n, s, ...rest] = f()"),
        same("const [n = 1, s] = f()"),
        same("let [n, s] = f()"),
        (long, "const [..] = f(..)"),
    ] {
        let message = SHORTER.replace("const [n, s] = f()", quoted);
        let using = user(&format!("{code};"));
        assert_reported(code, &split(TWO, ONE, &using), "b.ts", &message);
    }
}

#[test]
fn a_use_in_the_file_of_the_function() {
    let rest = "\nexport function g() {\n  return 1;\n}\n\nexport function h() {\n  return 2;\n}\n";
    let (base, x) = (format!("{TWO}{rest}"), format!("{ONE}{rest}"));
    let y = format!("{base}\n{USE}\n");
    assert_reported("same file", &[("a.ts", &base, &x, &y)], "a.ts", SHORTER);
}

#[test]
fn javascript_is_silent() {
    let (base, x, using) = (returns("[1, 'a']"), returns("[1]"), user(USE));
    let files = [
        ("a.js", base.as_str(), x.as_str(), base.as_str()),
        ("b.js", OLD_USER, OLD_USER, using.as_str()),
    ];
    assert_silent("javascript", &files);
}

/// From `[number, string]`, or as given, to something `[n, s]` may still fit.
#[test]
fn a_result_that_is_no_shorter_tuple_is_silent() {
    let using = user(USE);
    let types = |a: &str, b: &str| (typed(a), typed(b));
    let values = |a: &str, b: &str| (returns(a), returns(b));
    for (base, x) in [
        // Arrays.
        values("[1, 'a']", "[1]"),
        values("[1, 'a'] as const", "[1]"),
        values("[1, 'a']", "[1] as const"),
        types("[number, string]", "number[]"),
        types("number[]", "[number]"),
        types("number[]", "string[]"),
        (
            typed("number[]"),
            typed("number[]").replace("make()", "[1]"),
        ),
        // Rest elements.
        types("[number, string]", "[number, ...string[]]"),
        types("[number, string]", "[...string[]]"),
        types("[a: number, b: string]", "[a: number, ...r: string[]]"),
        types("[number, string, ...string[]]", "[number]"),
        types("[a: number, b: string, ...r: string[]]", "[a: number]"),
        values("[1, 'a'] as const", "[...a] as const"),
        values("[1, 'a', ...a] as const", "[1] as const"),
        // Optional elements.
        types("[number, string]", "[number, string?]"),
        types("[a: number, b: string]", "[a: number, b?: string]"),
        // As long, or longer.
        types("[number, string]", "[number, number]"),
        types("[number, string]", "[number, string, string]"),
        types("[number]", "[number, string]"),
        // Shorter, but by an element that is not read.
        types("[number, string, string]", "[number, string]"),
        // Doubt.
        values("[1, 'a', 2] as const", "[1, , ] as const"),
        values("[1, , 2] as const", "[1] as const"),
        values("[1, 'a'] as const", "[1] as const satisfies T"),
        types("[number, string]", "[number] | [number, string]"),
        types("[number, string]", "T"),
        (
            TWO_CONST.into(),
            "export function f(a?: 1) {\n  if (a) return [1] as const;\n  return [1] as const;\n}\n"
                .into(),
        ),
    ] {
        assert_ne!(base, x);
        assert_silent(&format!("{base}{x}"), &split(&base, &x, &using));
    }
}

#[test]
fn a_use_that_reads_no_lost_element_is_silent() {
    for code in [
        "const [n] = f()",
        "const [] = f()",
        "const [n, ,] = f()",
        "const [n, , ,] = f()",
        "const [n, ...rest] = f()",
        "const [n, s = 1] = f()",
        "const [n, [s] = [1]] = f()",
        "const { length } = f()",
        // Doubt.
        "const [n, s]: any = f()",
        "const [n, s] = f() as any",
        "const [n, s] = await f()",
        "const [n, s] = f().slice()",
        "// @ts-ignore\nconst [n, s] = f()",
        "function u(f: any) { const [n, s] = f() }",
    ] {
        assert_silent(code, &split(TWO, ONE, &user(&format!("{code};"))));
    }
}

#[test]
fn a_break_that_the_merge_did_not_make_is_silent() {
    let using = user(USE);
    let using = using.as_str();
    let more = format!("{using}export const more = 1;\n");
    let too_long = user("export const [a, b, c] = f();");
    let none = typed("[]");
    let a = ("a.ts", TWO, ONE, TWO);
    let b = ("b.ts", OLD_USER, OLD_USER, using);
    for (name, files) in [
        ("both on one side", [a, ("b.ts", OLD_USER, using, OLD_USER)]),
        (
            "the change alone",
            [a, ("b.ts", OLD_USER, OLD_USER, OLD_USER)],
        ),
        ("the use alone", [("a.ts", TWO, TWO, TWO), b]),
        (
            "already used in base",
            [a, ("b.ts", using, using, more.as_str())],
        ),
        (
            "too long for the old tuple",
            [a, ("b.ts", OLD_USER, OLD_USER, too_long.as_str())],
        ),
        ("already broken in base", [("a.ts", ONE, &none, ONE), b]),
        ("both made it shorter", [("a.ts", TWO, ONE, ONE), b]),
    ] {
        assert_silent(name, &files);
    }
    // The side that changed the function still has such a use itself.
    let own = "import { f } from './a';\nconst [n, s] = f();\n";
    assert_silent("its own use is broken", &[a, b, ("c.ts", own, own, own)]);
}
