//! A destructuring of a call that one side adds, after the other side changed
//! what the function returns (bead yonk-1lp83.209). Every case runs in both
//! side orders.
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the function
/// (`x`) and the version of the side that adds a use (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const LOAD: &str = "export function load() { return { x: 1, y: 2 } }\n";
const LOAD_X2: &str = "export function load() { return { x2: 1, y: 2 } }\n";
const OLD_USER: &str = "import { load } from \"./a\"\nexport const z = load\n";
const USE: &str = "export function u() { const { x } = load(); return x }";
const X_GONE: &str = "X removed `x` from what `load` returns, but Y added `const { x } = load()`";

const TUPLE: &str = "export function useK(): [number, () => void] { return [1, () => {}] }\n";
const OBJECT: &str =
    "export function useK(): { n: number; set: () => void } { return { n: 1, set: () => {} } }\n";
const K_USER: &str = "import { useK } from \"./a\"\nexport const z = useK\n";
const K_USE: &str = "export function u() { const [n, set] = useK(); set(); return n }";
const TO_OBJECT: &str =
    "X made `useK` return an object instead of an array, but Y added `const [n, set] = useK()`";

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

/// `OLD_USER` with `code` added.
fn user(code: &str) -> String {
    format!("{OLD_USER}{code}\n")
}

/// `a.ts` changed by x, and `b.ts` by y, from `OLD_USER` to `user`.
fn split<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.ts", base, x, base), ("b.ts", OLD_USER, OLD_USER, user)]
}

/// The same in JavaScript.
fn split_js<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("a.js", base, x, base), ("b.js", OLD_USER, OLD_USER, user)]
}

#[test]
fn a_key_that_is_gone() {
    assert_reported("bead", &split(LOAD, LOAD_X2, &user(USE)), "b.ts", X_GONE);
}

#[test]
fn a_tuple_that_became_an_object() {
    let using = format!("{K_USER}{K_USE}\n");
    let files = [
        ("a.ts", TUPLE, OBJECT, TUPLE),
        ("b.ts", K_USER, K_USER, using.as_str()),
    ];
    assert_reported("bead", &files, "b.ts", TO_OBJECT);
}

#[test]
fn forms_of_the_function() {
    let using = user(USE);
    for (name, base, x) in [
        (
            "arrow",
            "export const load = () => ({ x: 1 });\n",
            "export const load = () => ({ x2: 1 });\n",
        ),
        (
            "arrow with a block",
            "export const load = () => {\n  return { x: 1 };\n};\n",
            "export const load = () => {\n  return { x2: 1 };\n};\n",
        ),
        (
            "function expression",
            "export const load = function () {\n  return { x: 1 };\n};\n",
            "export const load = function () {\n  return { x2: 1 };\n};\n",
        ),
        (
            "as const",
            "export function load() {\n  return ({ x: 1 } as const);\n}\n",
            "export function load() {\n  return ({ x2: 1 } as const);\n}\n",
        ),
        (
            "written types",
            "export function load(): { x: number } {\n  return make();\n}\n",
            "export function load(): { x2: number } {\n  return make();\n}\n",
        ),
        (
            "a type was added",
            LOAD,
            "export function load(): { y: number } { return { y: 2 } }\n",
        ),
        (
            "object to tuple",
            LOAD,
            "export function load(): [number, number] { return [1, 2] }\n",
        ),
        (
            "object to array",
            LOAD,
            "export function load() { return [1, 2] }\n",
        ),
        (
            "object to array type",
            LOAD,
            "export function load(): readonly number[] { return [1, 2] }\n",
        ),
        (
            "nested returns",
            "export function load() {\n  const f = () => { return 1 };\n  return { x: f, 'y-z': 1, g() { return 2 } };\n}\n",
            "export function load() {\n  const f = () => { return 1 };\n  return { x2: f, 'y-z': 1, g() { return 2 } };\n}\n",
        ),
        (
            "export clause",
            "function load() { return { x: 1 } }\n\nexport { load };\n",
            "function load() { return { x2: 1 } }\n\nexport { load };\n",
        ),
    ] {
        assert_reported(name, &split(base, x, &using), "b.ts", X_GONE);
    }
}

#[test]
fn forms_of_the_use() {
    let long = "const { x: a_rather_long_name_for_x, y: another_long_name_for_y } = load()";
    let same = |code: &'static str| (code, code);
    for (code, quoted) in [
        same("const { x: a } = load()"),
        same("const { 'x': a } = load()"),
        same("let { x } = load()"),
        same("var { x } = load()"),
        // TypeScript rejects these with a default too.
        same("const { x = 1 } = load()"),
        same("const { x: a = 1 } = load()"),
        same("const { x, ...rest } = load()"),
        same("const { x } = load()!"),
        ("const a = 1, { x } = load()", "const { x } = load()"),
        ("const {\n  x,\n} = load()", "const { x, } = load()"),
        (long, "const { .. } = load(..)"),
        ("const { x } = load(`a`)", "const { .. } = load(..)"),
    ] {
        let message = X_GONE.replace("const { x } = load()", quoted);
        let using = user(code);
        assert_reported(code, &split(LOAD, LOAD_X2, &using), "b.ts", &message);
    }
}

#[test]
fn an_async_function_is_awaited() {
    let base = LOAD.replace("function", "async function");
    let x = LOAD_X2.replace("function", "async function");
    let using = user("export async function u() { const { x } = await load(); return x }");
    let message = X_GONE.replace("= load()", "= await load()");
    assert_reported("await", &split(&base, &x, &using), "b.ts", &message);
    assert_silent("no await", &split(&base, &x, &user(USE)));
    assert_silent("await of no promise", &split(LOAD, LOAD_X2, &using));
    assert_silent("became async", &split(LOAD, &x, &using));
}

#[test]
fn an_import_under_another_name() {
    let old = "import { load as get } from \"./a\"\nexport const z = get\n";
    let new = format!("{old}export const {{ x }} = get()\n");
    let files = [
        ("a.ts", LOAD, LOAD_X2, LOAD),
        ("b.ts", old, old, new.as_str()),
    ];
    let message = X_GONE.replace("= load()", "= get()");
    assert_reported("alias", &files, "b.ts", &message);
}

#[test]
fn a_use_in_the_file_of_the_function() {
    let rest =
        "\nexport function one() {\n  return 1;\n}\n\nexport function two() {\n  return 2;\n}\n";
    let (base, x) = (format!("{LOAD}{rest}"), format!("{LOAD_X2}{rest}"));
    let y = format!("{base}\n{USE}\n");
    assert_reported("same file", &[("a.ts", &base, &x, &y)], "a.ts", X_GONE);
}

#[test]
fn several_keys_are_one_finding() {
    let x = "export function load() { return { z: 1 } }\n";
    let message =
        "X removed `x` and `y` from what `load` returns, but Y added `const { x, y } = load()`";
    let using = user("const { x, y } = load()");
    assert_reported("one pattern", &split(LOAD, x, &using), "b.ts", message);
    let message = message.replace("{ x, y }", "{ x }");
    let using = user("const { x } = load()\nconst { y } = load()");
    assert_reported("two patterns", &split(LOAD, x, &using), "b.ts", &message);
}

#[test]
fn javascript() {
    let using = user(USE);
    assert_reported("a key", &split_js(LOAD, LOAD_X2, &using), "b.js", X_GONE);
    let array = "export function load() { return [1, 2] }\n";
    let message =
        "X made `load` return an object instead of an array, but Y added `const [a] = load()`";
    let using = user("const [a] = load()");
    assert_reported("an array", &split_js(array, LOAD, &using), "b.js", message);
    // Only the key without a default.
    let using = user("const { x, y = 1 } = load()");
    let gone = "export function load() { return { z: 1 } }\n";
    let message = X_GONE.replace("{ x }", "{ x, y = 1 }");
    assert_reported("default", &split_js(LOAD, gone, &using), "b.js", &message);
}

/// The first item of the bead's "Do not flag" list.
#[test]
fn a_default_in_javascript_is_silent() {
    for code in [
        "const { x = 1 } = load()",
        "const { x: a = 1 } = load()",
        "const { x: { b } = {} } = load()",
    ] {
        assert_silent(code, &split_js(LOAD, LOAD_X2, &user(code)));
    }
}

/// The items of that list about the function: each is changed from a result
/// with `x` to one without it.
#[test]
fn several_returns_a_spread_or_a_named_type_are_silent() {
    let several =
        "export function load(a) {\n  if (a) return { x: 1 };\n  return { x: 2, y: 1 };\n}\n";
    let spread = "export function load() { return { ...o, y: 2 } }\n";
    let imported = "import { R, S } from \"pkg\"\nexport function load(): R { return make() }\n";
    let named = "interface R { x: number }\nexport function load(): R { return make() }\n";
    for (name, base, x) in [
        ("several returns", several, several.replace("x: 2", "x2: 2")),
        (
            "one of several returns",
            LOAD,
            several.replace("x: ", "x2: "),
        ),
        ("a spread added", LOAD, spread.to_string()),
        ("a spread removed", spread, LOAD_X2.to_string()),
        (
            "a type from elsewhere",
            imported,
            imported.replace("(): R", "(): S"),
        ),
        (
            "to a type from elsewhere",
            LOAD,
            LOAD_X2.replace("()", "(): R"),
        ),
        (
            "a type of the file",
            named,
            named.replace("x: number", "x2: number"),
        ),
    ] {
        assert_ne!(base, x, "{name}");
        assert_silent(name, &split(base, &x, &user(USE)));
    }
}

#[test]
fn any_other_unknown_result_is_silent() {
    let to = |result: &str| {
        (
            LOAD.to_string(),
            format!("export function load(){result}\n"),
        )
    };
    // From `x` to `x2`.
    let both = |code: &str| (code.to_string(), code.replace("x:", "x2:"));
    for (base, x) in [
        to(": any { return { x2: 1 } }"),
        to(": { y: 1 } | { x: 1 } { return { y: 1 } }"),
        to(": { [k: string]: number } { return { y: 1 } }"),
        to(" { return { [k]: 1 } }"),
        to(" { return { '\\x78': 1 } }"),
        to(" { return { 1: 1 } }"),
        to(" { return { __proto__: p } }"),
        to(" { return make({ x2: 1 }) }"),
        to(" { return { x2: 1 } satisfies T }"),
        to(" { return { x2: 1 } as T }"),
        to(" { return { x: 3, y: 4 } }"),
        to(" { return { x: 1, y2: 2 } }"),
        to(": { x?: number } { return {} }"),
        both("export function load(): Promise<{ x: 1 }> { return p }\n"),
        both("export function* load() { return { x: 1 } }\n"),
        both("export function load(a) {\n  if (a) return { x: 1 };\n}\n"),
        both("export function load() {\n  const f = () => { return { x: 1 } };\n  f();\n}\n"),
        both("export const load: F = () => ({ x: 1 });\n"),
        both("export let load = () => ({ x: 1 });\n"),
        both("export function load(): { x: 1 };\nexport function load() { return { x: 1 } }\n"),
        both("export function load() { return { x: 1 } }\n\nload = other;\n"),
        both("function load() { return { x: 1 } }\nexport { other as load };\n"),
        both("function load() { return { x: 1 } }\nexport { load as other };\n"),
    ] {
        assert_ne!(base, x);
        assert_silent(&x, &split(&base, &x, &user(USE)));
    }
    let using = format!("{K_USER}{K_USE}\n");
    for (base, x) in [
        ("export function useK() { return [...a] }\n", OBJECT),
        (TUPLE, "export function useK(): [number] { return [1] }\n"),
        (
            TUPLE,
            "export function useK() { return { *[Symbol.iterator]() {} } }\n",
        ),
    ] {
        let files = [
            ("a.ts", base, x, base),
            ("b.ts", K_USER, K_USER, using.as_str()),
        ];
        assert_silent(x, &files);
    }
}

#[test]
fn a_use_in_doubt_is_silent() {
    for code in [
        "const { y } = load()",
        "const { ...rest } = load()",
        "const { [x]: a } = load()",
        "const { x }: any = load()",
        "const { x } = load() as any",
        "const { x } = (load as any)()",
        "const { x } = other.load()",
        "const { x } = other(load())",
        "const { x } = load().y",
        "function u(load: any) { const { x } = load() }",
        "function u() { const load = other; const { x } = load() }",
        "const { x } = load()\nload = other",
        "// @ts-ignore\nconst { x } = load()",
        "// @ts-expect-error\nconst { x } = load()",
        "// @ts-nocheck\nconst { x } = load()",
        "vi.mock('./a')\nconst { x } = load()",
    ] {
        assert_silent(code, &split(LOAD, LOAD_X2, &user(code)));
    }
}

#[test]
fn keys_that_are_always_there_are_silent() {
    let with = |key: &str| format!("export function load() {{ return {{ {key}: 1, y: 2 }} }}\n");
    for key in ["toString", "constructor", "valueOf", "hasOwnProperty"] {
        let using = user(&format!("const {{ {key} }} = load()"));
        assert_silent(key, &split(&with(key), LOAD_X2, &using));
    }
    let array = "export function load() { return [1] }\n";
    for key in ["length", "map", "at"] {
        let using = user(&format!("const {{ {key} }} = load()"));
        assert_silent(key, &split(&with(key), array, &using));
        // An object has none of these.
        let message = X_GONE
            .replace("`x`", &format!("`{key}`"))
            .replace("{ x }", &format!("{{ {key} }}"));
        assert_reported(key, &split(&with(key), LOAD_X2, &using), "b.ts", &message);
    }
}

#[test]
fn another_module_is_silent() {
    for old in [
        "import { load } from \"pkg\"\n",
        "import { load } from \"@/a\"\n",
        "import { load } from \"./other\"\n",
        "import load from \"./a\"\n",
        "import type { load } from \"./a\"\n",
    ] {
        let new = format!("{old}{USE}\n");
        let files = [
            ("a.ts", LOAD, LOAD_X2, LOAD),
            ("b.ts", old, old, new.as_str()),
        ];
        assert_silent(old, &files);
    }
    let using = user(USE);
    let ts = ("b.ts", OLD_USER, OLD_USER, using.as_str());
    let js = ("b.js", OLD_USER, OLD_USER, using.as_str());
    let home = |path| (path, LOAD, LOAD_X2, LOAD);
    assert_silent("two files fit", &[home("a.ts"), home("a/index.ts"), ts]);
    assert_silent("TypeScript uses JavaScript", &[home("a.js"), ts]);
    assert_silent("JavaScript uses TypeScript", &[home("a.ts"), js]);
}

#[test]
fn a_break_that_the_merge_did_not_make_is_silent() {
    let using = user(USE);
    let using = using.as_str();
    let more = format!("{using}export const more = 1\n");
    let gone = "export function load() { return { y: 2 } }\n";
    let a = ("a.ts", LOAD, LOAD_X2, LOAD);
    let b = ("b.ts", OLD_USER, OLD_USER, using);
    for (name, files) in [
        ("both on one side", [a, ("b.ts", OLD_USER, using, OLD_USER)]),
        (
            "the change alone",
            [a, ("b.ts", OLD_USER, OLD_USER, OLD_USER)],
        ),
        ("the use alone", [("a.ts", LOAD, LOAD, LOAD), b]),
        (
            "already used in base",
            [a, ("b.ts", using, using, more.as_str())],
        ),
        (
            "already broken in base",
            [("a.ts", LOAD_X2, gone, LOAD_X2), b],
        ),
        ("both removed the key", [("a.ts", LOAD, gone, gone), b]),
    ] {
        assert_silent(name, &files);
    }
    // The side that changed the function still has such a use itself.
    let own = "import { load } from \"./a\"\nconst { x } = load()\n";
    assert_silent("its own use is broken", &[a, b, ("c.ts", own, own, own)]);
}

/// Files outside the merge.
struct Repo(&'static str);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| (p == self.0).then(|| LOAD.to_string());
        paths.iter().map(text).collect()
    }
}

/// `./a` is `a.ts` before `a/index.ts`.
#[test]
fn an_unchanged_file_wins_over_the_index() {
    let using = user(USE);
    let files = [
        ("a/index.ts", LOAD, LOAD_X2, LOAD),
        ("b.ts", OLD_USER, OLD_USER, using.as_str()),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let texts = texts("index", &files, side);
        for (repo, want) in [("a.ts", 0), ("other.ts", 1)] {
            let found = check_merge_in(&versions(&files, &texts), &Repo(repo));
            assert_eq!(found.len(), want, "{side:?} {repo}: {found:?}");
        }
    }
}
