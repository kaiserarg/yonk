//! A TypeScript call one side adds whose object argument lacks a key the other
//! side made required (bead yonk-qlrmh). Every case runs in both side orders.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, base, the version of the side that changes the
/// parameter (`x`) and the version of the side that adds a call (`y`).
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const F: &str = "export function f({ a }: { a: number }) {
  return a;
}
";
const F_B: &str = "export function f({ a, b }: { a: number; b: number }) {
  return a + b;
}
";
const USE: &str = "import { f } from \"./f\";

export const x = f({ a: 1 });
";
const NEEDS_B: &str =
    "X made `b` a required key of the argument of `f`, but Y added `f({ a: 1 })`";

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
        let found: Vec<_> = found
            .iter()
            .filter(|f| f.kind == FindingKind::MissingField)
            .collect();
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// `f.ts` changed by x, and `b.ts` added by y.
fn added<'a>(base: &'a str, x: &'a str, user: &'a str) -> [File<'a>; 2] {
    [("f.ts", base, x, base), ("b.ts", "", "", user)]
}

/// A caller of `f` that ends with `code`.
fn user(code: &str) -> String {
    format!("import {{ f }} from \"./f\";\n\n{code}\n")
}

#[test]
fn the_beads_case_is_reported_once() {
    assert_reported("bead", &added(F, F_B, USE), "b.ts", NEEDS_B);
}

#[test]
fn signature_forms() {
    for (name, base, x) in [
        (
            "optional before",
            "export function f(p: { a: number; b?: number }) {\n  return p;\n}\n",
            "export function f(p: { a: number; b: number }) {\n  return p;\n}\n",
        ),
        (
            "arrow",
            "export const f = ({ a }: { a: number }) => a;\n",
            "export const f = ({ a, b }: { a: number; b: number }) => a + b;\n",
        ),
        (
            "function expression",
            "export const f = function (p: { a: number }) {\n  return p;\n};\n",
            "export const f = function (p: { a: number; b: number }) {\n  return p;\n};\n",
        ),
        (
            "export clause",
            "function f(p: { a: number }) {\n  return p;\n}\n\nexport { f };\n",
            "function f(p: { a: number; b: number }) {\n  return p;\n}\n\nexport { f };\n",
        ),
        (
            "this parameter and a comment",
            "export function f(this: void, /* p */ p: { a: number }) {\n  return p;\n}\n",
            "export function f(this: void, /* p */ p: { a: number; b: number }) {\n  return p;\n}\n",
        ),
        (
            "async, on several lines",
            "export async function f({\n  a,\n}: {\n  a: number;\n}) {\n  return a;\n}\n",
            "export async function f({\n  a,\n  b,\n}: {\n  a: number;\n  b: number;\n}) {\n  return a + b;\n}\n",
        ),
    ] {
        assert_reported(name, &added(base, x, USE), "b.ts", NEEDS_B);
    }
}

#[test]
fn call_forms() {
    let long = "f({ a: 1111111111111111111111111111, ñ: \"ééééééééééééééééééééééééééééééé\" })";
    for (name, text, quoted) in [
        (
            "several lines",
            user("export const x = f({\n  a: 1,\n});"),
            "f({ a: 1, })",
        ),
        ("parentheses", user("f(({ a: 1 }));"), "f(({ a: 1 }))"),
        ("empty", user("f({});"), "f({})"),
        ("a comment first", user("f(/* c */ { a: 1 });"), "f(/* c */ { a: 1 })"),
        ("long", user(&format!("{long};")), "f({ .. })"),
        ("template", user("f({ a: `1` });"), "f({ .. })"),
        (
            "aliased",
            "import { f as g } from \"./f\";\n\ng({ a: 1 });\n".into(),
            "g({ a: 1 })",
        ),
        (
            "aliased and long",
            format!("import {{ f as g }} from \"./f\";\n\ng{};\n", &long[1..]),
            "g({ .. })",
        ),
        (
            "beside harmless uses",
            user("export const all = [f, { f }];\ntype R = ReturnType<typeof f>;\nf({ a: 1 });"),
            "f({ a: 1 })",
        ),
    ] {
        let want = NEEDS_B.replace("f({ a: 1 })", quoted);
        assert_reported(name, &added(F, F_B, &text), "b.ts", &want);
    }
}

#[test]
fn a_second_parameter_is_reported() {
    let base = "export function f(n: number, o: { a: number }) {\n  return o;\n}\n";
    let x = base.replace("a: number", "a: number; b: number");
    let text = user("f(1, { a: 1 });");
    let want = NEEDS_B.replace("f({ a: 1 })", "f(1, { a: 1 })");
    assert_reported("second", &added(base, &x, &text), "b.ts", &want);
    assert_silent("spread before", &added(base, &x, &user("declare const n: [number];\nf(...n, { a: 1 });")));
}

#[test]
fn several_keys_are_listed() {
    let x = F.replace("a: number", "a: number; b: number; c: number");
    assert_reported(
        "two keys",
        &added(F, &x, USE),
        "b.ts",
        "X made `b` and `c` required keys of the argument of `f`, but Y added `f({ a: 1 })`",
    );
}

#[test]
fn a_call_in_the_home_file_is_reported() {
    let y = format!("{F}\nexport const one = 1;\nexport const two = 2;\nexport const x = f({{ a: 1 }});\n");
    let base = format!("{F}\nexport const one = 1;\nexport const two = 2;\n");
    let x = base.replace(F, F_B);
    assert_reported("home", &[("f.ts", &base, &x, &y)], "f.ts", NEEDS_B);
}

#[test]
fn one_finding_per_file() {
    let twice = user("f({ a: 1 });\nf({ a: 2 });");
    assert_reported("twice", &added(F, F_B, &twice), "b.ts", NEEDS_B);
}

#[test]
fn a_removed_key_is_reported() {
    let base = "export function f(p: { a: number; b?: number }) {\n  return p;\n}\n";
    let x = base.replace("b?", "b");
    let before = user("f({ a: 1, b: 2 });");
    let after = user("f({ a: 1 });");
    let files = [
        ("f.ts", base, x.as_str(), base),
        ("b.ts", before.as_str(), before.as_str(), after.as_str()),
    ];
    assert_reported("removed", &files, "b.ts", NEEDS_B);
}

#[test]
fn silent_calls() {
    for (name, code) in [
        ("variable", "const o = { a: 1, b: 2 };\nf(o);"),
        ("cast", "f({ a: 1 } as any);"),
        ("spread", "declare const o: { b: number };\nf({ a: 1, ...o });"),
        ("computed", "const k = \"b\";\nf({ a: 1, [k]: 2 });"),
        ("computed string", "f({ a: 1, [\"b\"]: 2 });"),
        ("escaped", "f({ a: 1, \"\\x62\": 2 });"),
        ("numeric", "f({ a: 1, 2: 2 });"),
        ("passed", "f({ a: 1, b: 2 });"),
        ("quoted", "f({ a: 1, \"b\": 2 });"),
        ("shorthand", "const b = 2;\nf({ a: 1, b });"),
        ("method", "f({ a: 1, b() {} });"),
        ("getter", "f({ a: 1, get b() { return 2; } });"),
        ("parameter", "const g = (f: any) => f({ a: 1 });"),
        ("bare parameter", "const g = (h: any) => h;\ng(f => f({ a: 1 }));"),
        ("destructured", "function g({ f }: any) { f({ a: 1 }); }"),
        ("const", "function g(h: any) { const f = h; f({ a: 1 }); }"),
        ("nested function", "function g() { function f(o: any) {} f({ a: 1 }); }"),
        ("catch", "try {} catch (f) { f({ a: 1 }); }"),
        ("expected error", "// @ts-expect-error\nf({ a: 1 });"),
        ("ignored error", "// @ts-ignore\nf({ a: 1 });"),
        ("member", "declare const o: any;\no.f({ a: 1 });"),
        ("comment", "// f({ a: 1 })"),
        ("no call", "export const g = f;"),
        ("no argument", "f();"),
    ] {
        assert_silent(name, &added(F, F_B, &user(code)));
    }
}

#[test]
fn silent_imports() {
    for (name, import) in [
        ("package", "import { f } from \"f\";"),
        ("default", "import f from \"./f\";"),
        ("namespace", "import * as f from \"./f\";"),
        ("another module", "import { f } from \"./g\";"),
        ("type", "import type { f } from \"./f\";"),
        ("another name", "import { g as f } from \"./f\";"),
    ] {
        let text = format!("{import}\n\nf({{ a: 1 }});\n");
        assert_silent(name, &added(F, F_B, &text));
    }
    assert_silent("js", &[("f.ts", F, F_B, F), ("b.js", "", "", USE)]);
    // Two files that `./f` can name.
    let two = [
        ("f.ts", F, F_B, F),
        ("f/index.ts", "", "", F),
        ("b.ts", "", "", USE),
    ];
    assert_silent("two homes", &two);
    let hidden = [F, F_B].map(|t| t.replace("export ", ""));
    assert_silent("not exported", &added(&hidden[0], &hidden[1], USE));
}

#[test]
fn silent_signatures() {
    let typed = |parameter: &str| format!("export function f({parameter}) {{\n  return 1;\n}}\n");
    let one = typed("p: { a: number }");
    let overload = |x: &str| {
        format!("export function f(p: {{ a: number }}): void;\nexport function f(p: {x}): void {{}}\n")
    };
    for (name, base, x) in [
        ("optional", one.clone(), typed("p: { a: number; b?: number }")),
        (
            "default",
            typed("{ a }: { a: number }"),
            typed("{ a, b = 1 }: { a: number; b: number }"),
        ),
        (
            "renamed default",
            typed("{ a }: { a: number }"),
            typed("{ a, b: c = 1 }: { a: number; b: number }"),
        ),
        (
            "overloads",
            overload("{ a: number }"),
            overload("{ a: number; b: number }"),
        ),
        (
            "index signature",
            one.clone(),
            typed("p: { a: number; b: number; [k: string]: number }"),
        ),
        (
            "intersection",
            typed("p: { a: number } & object"),
            typed("p: { a: number; b: number } & object"),
        ),
        (
            "union",
            one.clone(),
            typed("p: { a: number; b: number } | { a: number }"),
        ),
        (
            "generic",
            one.replace("f(", "f<T>("),
            typed("p: { a: number; b: T }").replace("f(", "f<T>("),
        ),
        (
            "another optional parameter",
            one.clone(),
            typed("p: { a: number; b: number }, q?: number"),
        ),
        (
            "rest",
            typed("...p: { a: number }[]"),
            typed("...p: { a: number; b: number }[]"),
        ),
        (
            "annotated const",
            "export const f: any = (p: { a: number }) => p;\n".into(),
            "export const f: any = (p: { a: number; b: number }) => p;\n".into(),
        ),
        (
            "let",
            "export let f = (p: { a: number }) => p;\n".into(),
            "export let f = (p: { a: number; b: number }) => p;\n".into(),
        ),
    ] {
        assert_silent(name, &added(&base, &x, USE));
    }
}

#[test]
fn a_named_type_is_reported_once_by_the_fields_check() {
    let base = "export interface P { a: number }\nexport function f(p: P) {\n  return p;\n}\n";
    let x = base.replace("a: number", "a: number; b: number");
    for (_, found) in both_orders("named", &added(base, &x, USE)) {
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].kind, FindingKind::MissingField);
    }
}

#[test]
fn breaks_the_merge_did_not_cause_are_silent() {
    let other = user("export const y = 1;");
    let both = user("export const y = 1;\nf({ a: 1 });");
    assert_silent("one side", &[("f.ts", F, F_B, F), ("b.ts", "", USE, "")]);
    assert_silent("both signatures", &[("f.ts", F, F_B, F_B), ("b.ts", "", "", USE)]);
    assert_silent("broken in base", &[("f.ts", F_B, F_B, F_B), ("b.ts", "", "", USE)]);
    assert_silent("x left it broken", &[("f.ts", F, F_B, F), ("b.ts", USE, USE, USE)]);
    let files = [
        ("f.ts", F, F_B, F),
        ("a.ts", USE, USE, USE),
        ("b.ts", other.as_str(), other.as_str(), both.as_str()),
    ];
    assert_silent("x broke another call", &files);
}

#[test]
fn a_signature_change_the_merge_dropped_is_silent() {
    let home = [F, F_B, F, F].map(String::from);
    let caller = ["", "", USE, USE].map(String::from);
    let found = run(&["f.ts", "b.ts"], &[home, caller]);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn texts_that_do_not_parse_give_no_finding() {
    let paths = ["f.ts", "b.ts"];
    let home = [F, F_B, F, F_B].map(String::from);
    let caller = ["", "", USE, USE].map(String::from);
    let own = |home: &[String; 4], caller: &[String; 4]| {
        run(&paths, &[home.clone(), caller.clone()])
            .iter()
            .any(|f| f.message.contains("required key"))
    };
    assert!(own(&home, &caller));
    for v in 0..4 {
        for text in ["", "export function f({ a", "export const f = (", "<<<"] {
            let mut broken = home.clone();
            broken[v] = text.into();
            assert!(!own(&broken, &caller), "home {v} {text:?}");
        }
    }
    // Every prefix of the caller: no panic, and only a whole call is reported.
    let text = user("export const é = \"ñ\";\nf({ a: 1 });");
    let whole = text.find("a: 1 })").unwrap() + "a: 1 })".len();
    for (end, _) in text.char_indices() {
        let caller = ["", "", &text, &text[..end]].map(String::from);
        assert!(!own(&home, &caller) || end >= whole, "{end}");
    }
}
