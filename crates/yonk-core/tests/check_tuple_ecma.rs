//! An array literal of the old length, `const p: P = [1, 2]` or `f([1, 2])`,
//! that one side adds after the other side changed how many elements the tuple
//! type `P` has: git merges it clean and it no longer compiles (bead
//! yonk-1lp83.336).
use yonk_core::checks::{
    check, check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that changes the type, and
/// that of the side that adds the literal.
type File<'a> = (&'a str, [&'a str; 3]);

const P: &str = "export type P = [number, number];\n";
const P3: &str = "export type P = [number, number, number];\n";
const A: File = ("a.ts", [P, P3, P]);
/// `P` and the function `f` that takes one.
const F: &str = "export type P = [number, number];\n\nexport function f(p: P) {\n  return p;\n}\n";
const F3: &str =
    "export type P = [number, number, number];\n\nexport function f(p: P) {\n  return p;\n}\n";
const AF: File = ("a.ts", [F, F3, F]);
const PAD: &str = "\nexport function pad() {\n  one();\n  two();\n}\n\n";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// The files outside the merge.
struct Repo<'a>(&'a [(&'a str, &'a str)]);

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Git's clean merge of `files`, checked with the type changed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, changed, used])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*changed, *used),
                MergeSide::Theirs => (*used, *changed),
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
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

/// The finding for `P` that went from the length `old` to `new`; `code` is the
/// part of the message on what the other side added.
fn want(path: &str, [old, new]: [&str; 2], code: &str, side: MergeSide) -> Finding {
    let (label, other) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: "P".to_string(),
        side: Some(side),
        message: format!(
            "{label} made `P` a tuple of length {new} instead of {old}, but {other} added {code}"
        ),
    }
}

/// Exactly one finding in both side orders, for `code` in `path`.
fn assert_resized(name: &str, files: &[File], path: &str, lengths: [&str; 2], code: &str) {
    assert_parses(name, files);
    for side in SIDES {
        let found = findings(name, files, side, None);
        let code = format!("`{code}`");
        assert_eq!(found, [want(path, lengths, &code, side)], "{name}");
    }
}

/// [`assert_resized`] from two elements to three, in `b.ts`.
fn assert_found(name: &str, files: &[File], code: &str) {
    assert_resized(name, files, "b.ts", ["2", "3"], code);
}

/// No finding but [`FindingKind::BothEdited`], which is no break.
fn assert_silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    for side in SIDES {
        let mut found = findings(name, files, side, None);
        found.retain(|f| f.kind != FindingKind::BothEdited);
        assert_eq!(found, [], "{name}");
    }
}

/// `b.ts` with `text` added by the other side.
fn added(text: &str) -> File<'_> {
    ("b.ts", ["", "", text])
}

/// `b.ts` that imports `P` and `f` and has `code`, all added.
fn with(code: &str) -> String {
    format!("import {{ P, f }} from './a';\n{code}\n")
}

#[test]
fn bead_cases() {
    let z = "export const z = 0;";
    let b = "import { P } from './a';\n\nexport const p: P = [1, 2];\n\nexport const z = 0;";
    for end in ["", "\n"] {
        let [p, p3, f, f3] = [P, P3, F, F3].map(|t| format!("{}{end}", t.trim_end()));
        let [z, b] = [z, b].map(|t| format!("{t}{end}"));
        let files = [
            ("a.ts", [p.as_str(), &p3, &p]),
            ("b.ts", [z.as_str(), &z, &b]),
        ];
        assert_found("ts-tuple", &files, "p: P = [1, 2]");
        let b = b
            .replace("{ P }", "{ f }")
            .replace("p: P = [1, 2]", "q = f([1, 2])");
        let files = [
            ("a.ts", [f.as_str(), &f3, &f]),
            ("b.ts", [z.as_str(), &z, &b]),
        ];
        assert_found("ts-tuple-arg", &files, "f([1, 2])");
    }
}

#[test]
fn reported_for_each_kind_of_use() {
    #[rustfmt::skip]
    let table = [
        ("let", "import { P } from './a';\nexport let p: P = [1, 2];\n", "p: P = [1, 2]"),
        ("parentheses", "import { P } from './a';\nexport const p: P = ([1, 2]);\n", "p: P = ([1, 2])"),
        ("trailing comma", "import { P } from './a';\nexport const p: P = [\n  1, // one\n  2,\n];\n",
            "p: P = [ 1, // one 2, ]"),
        ("local", "import { P } from './a';\nexport function g() {\n  const p: P = [1, 2];\n  return p;\n}\n",
            "p: P = [1, 2]"),
        ("return", "import { P } from './a';\nexport function g(): P {\n  return [1, 2];\n}\n", "return [1, 2]"),
        ("return in a branch",
            "import { P } from './a';\nexport function g(a: P): P {\n  if (a[0]) {\n    return [1, 2];\n  }\n  return a;\n}\n",
            "return [1, 2]"),
        ("return in a method",
            "import { P } from './a';\nexport class C {\n  g(): P {\n    return [1, 2];\n  }\n}\n", "return [1, 2]"),
        ("arrow body", "import { P } from './a';\nexport const g = (): P => [1, 2];\n", "(): P => [1, 2]"),
        ("return in an arrow", "import { P } from './a';\nexport const g = (): P => {\n  return [1, 2];\n};\n",
            "return [1, 2]"),
        ("satisfies", "import { P } from './a';\nexport const p = [1, 2] satisfies P;\n", "[1, 2] satisfies P"),
        ("type import", "import type { P } from './a';\nexport const p: P = [1, 2];\n", "p: P = [1, 2]"),
        ("alias", "import { P as Q } from './a.js';\nexport const p: Q = [1, 2];\n", "p: Q = [1, 2]"),
        ("namespace import", "import * as ns from './a';\nexport const p: ns.P = [1, 2];\n", "p: ns.P = [1, 2]"),
        ("argument", "import { f } from './a';\nf([1, 2]);\n", "f([1, 2])"),
        ("alias of the function", "import { f as g } from './a';\ng([1, 2]);\n", "g([1, 2])"),
        ("function of a namespace import", "import * as ns from './a';\nns.f([1, 2]);\n", "ns.f([1, 2])"),
        ("twice", "import { f } from './a';\nf([1, 2]);\nf([1, 2]);\n", "f([1, 2])"),
    ];
    for (name, text, code) in table {
        assert_found(name, &[AF, added(text)], code);
    }
    let text = "import { P } from './a';\nexport const p: P = [1, 2];\n";
    let files = [A, ("b.tsx", ["", "", text])];
    assert_resized("tsx", &files, "b.tsx", ["2", "3"], "p: P = [1, 2]");
}

#[test]
fn reported_for_each_kind_of_function() {
    #[rustfmt::skip]
    let table = [
        ("second parameter", "export function f(a: string, p: P) {\n  return p;\n}\n", "f('a', [1, 2])"),
        ("optional parameter", "export function f(p?: P) {\n  return p;\n}\n", "f([1, 2])"),
        ("before a rest parameter", "export function f(p: P, ...r: number[]) {\n  return p;\n}\n", "f([1, 2], 3)"),
        ("this parameter", "export function f(this: void, p: P) {\n  return p;\n}\n", "f([1, 2])"),
        ("arrow function", "export const f = (p: P) => p;\n", "f([1, 2])"),
        ("function expression", "export const f = function (p: P) {\n  return p;\n};\n", "f([1, 2])"),
        ("async function", "export async function f(p: P) {\n  return p;\n}\n", "f([1, 2])"),
        ("spread after it", "export function f(p: P, a?: number) {\n  return p;\n}\n", "f([1, 2], ...[])"),
    ];
    for (name, function, call) in table {
        let [a, a3] = [P, P3].map(|p| format!("{p}\n{function}"));
        let text = with(&format!("{call};"));
        assert_found(name, &[("a.ts", [&a, &a3, &a]), added(&text)], call);
    }
}

#[test]
fn reported_for_each_kind_of_change() {
    #[rustfmt::skip]
    let table = [
        ("named elements", "[a: number, b: number]", "[a: number, b: number, c: number]", ["2", "3"]),
        ("one per line", "[\n  number,\n  number,\n]", "[\n  number,\n  number,\n  string,\n]", ["2", "3"]),
        ("removed", "[number, number]", "[number]", ["2", "1"]),
        ("emptied", "[number, number]", "[]", ["2", "0"]),
        ("optional became required", "[number, number, number?]", "[number, number, number]", ["2 to 3", "3"]),
        ("optional removed", "[number, number?]", "[number]", ["1 to 2", "1"]),
        ("required and optional", "[number, number]", "[number, number, number, number?]", ["2", "3 to 4"]),
    ];
    let text = with("export const p: P = [1, 2];");
    for (name, before, after, lengths) in table {
        let [a, a2] = [before, after].map(|t| format!("export type P = {t};\n"));
        let files = [("a.ts", [a.as_str(), &a2, &a]), added(&text)];
        assert_resized(name, &files, "b.ts", lengths, "p: P = [1, 2]");
    }
}

#[test]
fn reported_across_three_files_and_in_one() {
    let f = "import { P } from './a';\nexport function f(p: P) {\n  return p;\n}\n";
    let call = "import { f } from './f';\nexport const q = f([1, 2]);\n";
    let files = [A, ("f.ts", [f; 3]), added(call)];
    assert_found("three files", &files, "f([1, 2])");

    for (line, code) in [
        ("const p: P = [1, 2];", "p: P = [1, 2]"),
        ("f([1, 2]);", "f([1, 2])"),
    ] {
        let used = format!("{F}{PAD}{line}\n");
        let versions = [format!("{F}{PAD}"), format!("{F3}{PAD}"), used];
        let file = ("b.ts", versions.each_ref().map(String::as_str));
        assert_found("one file", &[file], code);
        // Not exported, but the file is a module.
        let private = versions
            .each_ref()
            .map(|t| t.replace("export type", "type"));
        let file = ("b.ts", private.each_ref().map(String::as_str));
        assert_found("private", &[file], code);
    }
}

#[test]
fn long_code_is_not_quoted() {
    let text = with(&format!("export const p: P = [{}, `b`];", "1".repeat(9)));
    let long = with(&format!("export const p: P = [{}, 2];", "1".repeat(90)));
    for text in [text, long] {
        for side in SIDES {
            let found = findings("long", &[A, added(&text)], side, None);
            let want = want("b.ts", ["2", "3"], "an array of 2 elements", side);
            assert_eq!(found, [want]);
        }
    }
}

#[test]
fn two_uses_are_two_findings() {
    let text = with("export const p: P = [1, 2];\nexport const q = f([3, 4]);");
    for side in SIDES {
        let want = ["`f([3, 4])`", "`p: P = [1, 2]`"].map(|c| want("b.ts", ["2", "3"], c, side));
        assert_eq!(findings("two", &[AF, added(&text)], side, None), want);
    }
}

#[test]
fn added_elements_that_are_optional_or_a_rest() {
    let text = with("export const p: P = [1, 2];");
    for (before, after) in [
        ("[number, number]", "[number, number, number?]"),
        (
            "[a: number, b: number]",
            "[a: number, b: number, c?: number]",
        ),
        ("[number, number]", "[number, number, ...number[]]"),
        (
            "[a: number, b: number]",
            "[a: number, b: number, ...c: number[]]",
        ),
    ] {
        let [a, a2] = [before, after].map(|t| format!("export type P = {t};\n"));
        assert_silent(after, &[("a.ts", [&a, &a2, &a]), added(&text)]);
    }
}

#[test]
fn literals_with_a_spread_or_a_cast() {
    for code in [
        "export const p: P = [...a, 2];",
        "export const p: P = [1, 2, ...a];",
        "export const p = [1, 2] as P;",
        "export const p: P = [1, 2] as any;",
        "export const p: P = <any>[1, 2];",
        "export const p: P = [1, 2] as unknown as P;",
        "export const p = [1, 2] as const satisfies P;",
        "f([1, 2] as any);",
        "f([1, ...a]);",
        "export function g(): P {\n  return [1, 2] as any;\n}",
        "export const g = (): P => [1, ...a];",
    ] {
        assert_silent(code, &[AF, added(&with(code))]);
    }
}

#[test]
fn aliases_that_are_no_plain_tuple() {
    #[rustfmt::skip]
    let table = [
        ("type parameters", "export type P<T = number> = [T, T];\n", "export type P<T = number> = [T, T, T];\n"),
        ("union", "export type P = [number, number] | null;\n", "export type P = [number, number, number] | null;\n"),
        ("readonly", "export type P = readonly [number, number];\n",
            "export type P = readonly [number, number, number];\n"),
        ("array", P, "export type P = Array<number>;\n"),
        ("array of tuples", "export type P = [number, number][];\n", "export type P = [number, number, number][];\n"),
        ("object", P, "export type P = { 0: number; 1: number };\n"),
        ("another alias", "type Q = [number, number];\nexport type P = Q;\n",
            "type Q = [number, number, number];\nexport type P = Q;\n"),
    ];
    let text = with("export const p: P = [1, 2];");
    for (name, before, after) in table {
        assert_silent(name, &[("a.ts", [before, after, before]), added(&text)]);
    }
    let twice = [P, P3, P].map(|p| format!("{p}{PAD}export type P = [string, string];\n"));
    let file = ("a.ts", twice.each_ref().map(String::as_str));
    assert_silent("declared twice", &[file, added(&text)]);
    let value = [P, P3, P].map(|p| format!("{p}{PAD}export const P = 1;\n"));
    let file = ("a.ts", value.each_ref().map(String::as_str));
    assert_silent("a value of that name", &[file, added(&text)]);
}

#[test]
fn already_broken() {
    let text = with("export const p: P = [1, 2];");
    let more = format!("{text}{PAD}export const q: P = [3, 4];\n");
    let four = "export type P = [number, number, number, number];\n";
    assert_silent(
        "in base",
        &[("a.ts", [P3, four, P3]), ("b.ts", [&text, &text, &more])],
    );
    assert_silent(
        "by the changing side",
        &[A, ("b.ts", [&text, &text, &more])],
    );
    let wrong = with("export const o: P = [1];\nexport const p: P = [1, 2];");
    assert_silent("by the adding side", &[A, added(&wrong)]);
    let home = format!("{P}{PAD}const o: P = [1];\n");
    let home3 = home.replace(P, P3);
    let file = ("a.ts", [home.as_str(), &home3, &home]);
    assert_silent("in the file of the type", &[file, added(&text)]);
}

#[test]
fn one_side_only() {
    let u0 = with("export const z = 0;");
    let u = with("export const z = 0;\nexport const p: P = [1, 2];");
    assert_silent("both by one side", &[A, ("b.ts", [&u0, &u, &u0])]);
    assert_silent("type only", &[A, ("b.ts", [&u0; 3])]);
    assert_silent("use only", &[("a.ts", [P; 3]), ("b.ts", [&u0, &u0, &u])]);
    // The changing side updated the old use, the other one left it.
    let updated = u.replace("[1, 2]", "[1, 2, 3]");
    let edited = u.replace("import", "// Uses P.\n\nimport");
    assert_silent("use updated", &[A, ("b.ts", [&u, &updated, &edited])]);
}

#[test]
fn both_sides_change_the_type() {
    let text = with("export const p: P = [1, 2, 3];");
    let same = ("a.ts", [P, P3, P3]);
    assert_silent("the same way", &[same, added(&text)]);
    let base = "export type P = [\n  number,\n  number,\n  string,\n  string,\n];\n";
    let first = base.replacen("  number,\n", "", 1);
    let last = base.replace("  string,\n]", "  string,\n  string,\n]");
    let text = with("export const p: P = [1, 2, 'a', 'b', 'c'];");
    assert_silent(
        "differently",
        &[("a.ts", [base, &first, &last]), added(&text)],
    );
}

#[test]
fn doubt_about_the_use() {
    #[rustfmt::skip]
    let table = [
        ("type parameter", "import { P } from './a';\nexport function g<P extends number[]>(a: P) {\n  const p: P = [1, 2] as any;\n  const q: P = [1, 2];\n}\n"),
        ("own type", "import { f } from './a';\ntype P = [number, number];\nexport const p: P = [1, 2];\n"),
        ("local type", "import { P } from './a';\nexport function g() {\n  type P = [number, number];\n  const p: P = [1, 2];\n}\n"),
        ("local function", "import { f } from './a';\nexport function g(f: (a: number[]) => void) {\n  f([1, 2]);\n}\n"),
        ("package", "import { P } from 'a';\nexport const p: P = [1, 2];\n"),
        ("path alias", "import { P } from '@/a';\nexport const p: P = [1, 2];\n"),
        ("default import", "import P from './a';\nexport const p: P = [1, 2];\n"),
        ("not imported", "export const p: P = [1, 2];\n"),
        ("another type around P", "import { P } from './a';\nexport const p: Partial<P> = [1, 2];\n"),
        ("union with P", "import { P } from './a';\nexport const p: P | number[] = [1, 2];\n"),
        ("array of P", "import { P } from './a';\nexport const p: P[] = [[1, 2, 3]];\n"),
        ("hole", "import { P } from './a';\nexport const p: P = [1, , 2];\n"),
        ("new length", "import { P, f } from './a';\nexport const p: P = [1, 2, 3];\n"),
        ("method", "import { f } from './a';\nexport const o = { f(a: number[]) {} };\no.f([1, 2]);\n"),
        ("spread before it", "import { f } from './a';\nf(...[], [1, 2]);\n"),
        ("too many arguments", "import { f } from './a';\nf([1, 2], 3);\n"),
        ("type arguments", "import { f } from './a';\nf<number>([1, 2]);\n"),
        ("ts-ignore", "import { P } from './a';\n// @ts-ignore\nexport const p: P = [1, 2];\n"),
        ("ts-expect-error in a function",
            "import { P } from './a';\nexport function g(): P {\n  // @ts-expect-error later\n  return [1, 2];\n}\n"),
        ("ts-ignore in a call", "import { f } from './a';\nf(\n  // @ts-ignore\n  [1, 2],\n);\n"),
        ("ts-nocheck", "// @ts-nocheck\nimport { P } from './a';\nexport const p: P = [1, 2];\n"),
        ("async", "import { P } from './a';\nexport async function g(): P {\n  return [1, 2];\n}\n"),
        ("async arrow", "import { P } from './a';\nexport const g = async (): P => [1, 2];\n"),
        ("generator", "import { P } from './a';\nexport function* g(): P {\n  return [1, 2];\n}\n"),
        ("generator method",
            "import { P } from './a';\nexport class C {\n  *g(): P {\n    return [1, 2];\n  }\n}\n"),
        ("return of an inner function",
            "import { P } from './a';\nexport function g(a: P): P {\n  [1].map(() => {\n    return [1, 2];\n  });\n  return a;\n}\n"),
        ("in a namespace", "import { P } from './a';\nnamespace N {\n  export const p: P = [1, 2];\n}\n"),
        ("comment", "import { P } from './a';\n// const p: P = [1, 2];\nexport const q = [1, 2];\n"),
    ];
    for (name, text) in table {
        assert_silent(name, &[AF, added(text)]);
    }
    let text = with("export const p: P = [1, 2];");
    assert_silent("d.ts", &[A, ("b.d.ts", ["", "", &text])]);
}

#[test]
fn a_literal_of_a_length_base_refused() {
    // Broken on the adding side already, or fine with the new type.
    assert_silent(
        "one element",
        &[AF, added(&with("export const p: P = [1];"))],
    );
    let [a, a3] = ["[number, number?]", "[number, number, number?]"]
        .map(|t| format!("export type P = {t};\n"));
    let text = with("export const p: P = [1, 2];");
    assert_silent("still taken", &[("a.ts", [&a, &a3, &a]), added(&text)]);
}

#[test]
fn doubt_about_the_function() {
    #[rustfmt::skip]
    let table = [
        ("overloads",
            "export function f(p: P): void;\nexport function f(p: number[]): void;\nexport function f(p: any) {}\n"),
        ("type parameters", "export function f<T>(p: P) {\n  return p;\n}\n"),
        ("type parameter P", "export function f<P>(p: P) {\n  return p;\n}\n"),
        ("wider parameter", "export function f(p: P | number[]) {\n  return p;\n}\n"),
        ("rest parameter", "export function f(...p: P) {\n  return p;\n}\n"),
        ("no written type", "export const f = (p) => p;\n"),
        ("arrow without parentheses", "export const f = p => p;\n"),
        ("typed constant", "export const f: (p: number[]) => void = (p: P) => p;\n"),
        ("let", "export let f = (p: P) => p;\n"),
        ("not at the top", "export function g() {\n  function f(p: P) {}\n}\n"),
        ("exported by a list", "function f(p: P) {}\nexport { f };\n"),
        ("default export", "export default function f(p: P) {}\n"),
        ("declare", "export declare function f(p: P): void;\n"),
    ];
    for (name, function) in table {
        let [a, a3] = [P, P3].map(|p| format!("{p}\n{function}"));
        let text = "import { f } from './a';\nf([1, 2]);\n";
        assert_silent(name, &[("a.ts", [&a, &a3, &a]), added(text)]);
    }
}

#[test]
fn doubt_about_the_type() {
    let text = with("export const p: P = [1, 2];");
    let augment =
        "import './a';\ndeclare module './a' {\n  export function f(p: number[]): void;\n}\n";
    let call = "import { f } from './a';\nf([1, 2]);\n";
    assert_silent("declare module", &[AF, ("d.ts", [augment; 3]), added(call)]);
    let augment = "import './a';\ndeclare module './a' {\n  interface P {}\n}\n";
    assert_silent(
        "declare module, P",
        &[A, ("d.ts", [augment; 3]), added(&text)],
    );

    let script = [P, P3, P].map(|p| p.replace("export ", ""));
    let file = ("a.ts", script.each_ref().map(String::as_str));
    assert_silent("script", &[file, added(&text)]);
    let listed = script.each_ref().map(|p| format!("{p}export {{ P }};\n"));
    let file = ("a.ts", listed.each_ref().map(String::as_str));
    assert_silent("exported by a list", &[file, added(&text)]);
    let barrel = text.replace("./a", "./c");
    let file = ("c.ts", ["export { P, f } from './a';\n"; 3]);
    assert_silent("barrel", &[A, file, added(&barrel)]);
    assert_silent(
        "two files of that path",
        &[A, ("a/index.ts", [P; 3]), added(&text)],
    );
}

#[test]
fn a_file_outside_the_merge_wins_over_an_index() {
    let text = with("export const p: P = [1, 2];");
    let f = "import { P } from './a';\nexport function f(p: P) {\n  return p;\n}\n";
    let call = "import { f } from './f';\nf([1, 2]);\n";
    let home = ("a/index.ts", [P, P3, P]);
    let through = [home, ("f.ts", [f; 3]), added(call)];
    for (files, code) in [
        (&[home, added(&text)][..], "`p: P = [1, 2]`"),
        (&through[..], "`f([1, 2])`"),
    ] {
        for side in SIDES {
            let found = findings("shadowed", files, side, Some(&Repo(&[("a.ts", P)])));
            assert_eq!(found, []);
            let found = findings("index", files, side, Some(&Repo(&[])));
            assert_eq!(found, [want("b.ts", ["2", "3"], code, side)]);
        }
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "export type P = [number, number];\nconst p: P = [1, 2];\n",
        "export type P = [number, number, number];\nconst p: P = [,];\nf([1, 2]);\n",
        "export type P = [];\nexport function f(p: P) {}\nf([], [1, 2]);\n",
        "export type P = [é: 'ü', ß?: number];\nconst p: P = ['é', 2];\n",
        "export type P = [number, number\nconst p: P = [1, 2\n",
        "export type P = [\nreturn [1, 2];\n",
        "export type P = [a?, b];\nreturn [1, 2];\n",
        "export type P =\n[1, 2] satisfies P;\n",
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
