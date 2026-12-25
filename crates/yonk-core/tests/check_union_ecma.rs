//! A string one side removes from a TypeScript union that the other side starts
//! to use: git merges it clean and it no longer compiles (bead yonk-szjbb).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::parse::parse_entities;
use yonk_core::Language;

/// A path with its base, the version of the side that removes the string, and
/// that of the side that adds the use.
type File<'a> = (&'a str, [&'a str; 3]);

const M: &str = "export type Mode = \"fast\" | \"slow\" | \"auto\";\n";
const M_LESS: &str = "export type Mode = \"fast\" | \"auto\";\n";
const MODE: File = ("m.ts", [M, M_LESS, M]);
const B: &str = "import { Mode } from \"./m\";\n\nexport const m: Mode = \"slow\";\n";
const RETURN: &str = "function g(): Mode {\n  return 'slow';\n}";
const COMPARISON: &str = "function g(m: Mode) {\n  return m === 'slow';\n}";
const PAD: &str = "\nfunction pad() {\n  one();\n  two();\n}\n\n";

/// Git's clean merge of `files`, checked with the string removed by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged: Vec<(&str, [&str; 3], String)> = files
        .iter()
        .map(|(path, [base, remover, user])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (*remover, *user),
                MergeSide::Theirs => (*user, *remover),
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

/// Exactly one finding in both side orders: `"slow"` left `Mode`, and the other
/// side added `added` in `path`.
fn assert_found(name: &str, files: &[File], path: &str, added: &str) {
    assert_parses(name, files);
    for (side, label, other) in [
        (MergeSide::Ours, "ours", "theirs"),
        (MergeSide::Theirs, "theirs", "ours"),
    ] {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "Mode".to_string(),
            side: Some(side),
            message: format!(
                "{label} removed `\"slow\"` from `Mode`, but {other} added `{added}`"
            ),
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

/// `added` in a new file that imports `Mode` from `m.ts`.
fn importing(added: &str) -> String {
    format!("import {{ Mode }} from './m';\n{added}\n")
}

#[test]
fn bead_case() {
    let files = [MODE, ("b.ts", ["", "", B])];
    assert_found("bead", &files, "b.ts", "const m: Mode = \"slow\"");
}

#[test]
fn bead_return_and_comparison() {
    let a = (
        "a.ts",
        [
            "export type M = 'x' | 'y';\n",
            "export type M = 'x';\n",
            "export type M = 'x' | 'y';\n",
        ],
    );
    let base = "export const u = 0;\n";
    for (name, user, added) in [
        (
            "ts-union-return",
            "import { M } from './a';\nexport function g(): M {\n  return 'y';\n}\n",
            "return 'y'",
        ),
        (
            "ts-union-assign",
            "import { M } from './a';\nexport function g(m: M) {\n  return m === 'y';\n}\n",
            "m === 'y'",
        ),
    ] {
        let files = [a, ("u.ts", [base, base, user])];
        assert_parses(name, &files);
        for (side, label, other) in [
            (MergeSide::Ours, "ours", "theirs"),
            (MergeSide::Theirs, "theirs", "ours"),
        ] {
            let want = Finding {
                path: Some("u.ts".to_string()),
                kind: FindingKind::MissingField,
                symbol: "M".to_string(),
                side: Some(side),
                message: format!("{label} removed `\"y\"` from `M`, but {other} added `{added}`"),
            };
            assert_eq!(findings(name, &files, side), [want], "{name}");
        }
    }
}

#[test]
fn check_of_one_file() {
    let added = "const m: Mode = \"slow\";\n";
    let base = format!("{M}{PAD}");
    let ours = format!("{M_LESS}{PAD}");
    let (theirs, merged) = (format!("{base}{added}"), format!("{ours}{added}"));
    let found = check(Language::TypeScript, &base, &ours, &theirs, &merged);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].path, None);
    assert_eq!(
        found[0].message,
        "ours removed `\"slow\"` from `Mode`, but theirs added `const m: Mode = \"slow\"`"
    );
}

#[test]
fn reported() {
    #[rustfmt::skip]
    let table = [
        ("let", "let m: Mode = \"slow\";", "let m: Mode = \"slow\""),
        ("single quotes", "const m: Mode = 'slow';", "const m: Mode = 'slow'"),
        ("in a function", "function g() {\n  const m: Mode = 'slow';\n  return m;\n}", "const m: Mode = 'slow'"),
        ("parameter default", "function g(m: Mode = 'slow') {}", "m: Mode = 'slow'"),
        ("arrow parameter", "const g = (m: Mode = 'slow') => m;", "m: Mode = 'slow'"),
        ("argument", "function g(a: number, m?: Mode) {}\ng(1, 'slow');", "g(1, 'slow')"),
        ("object key", "interface O { mode: Mode; n: number }\nconst o: O = { n: 1, mode: 'slow' };", "mode: 'slow'"),
        ("quoted key", "interface O { 'mode'?: Mode }\nconst o: O = { \"mode\": 'slow' };", "\"mode\": 'slow'"),
        ("object argument", "interface O { mode: Mode }\nfunction g(o: O) {}\ng({ mode: 'slow' });", "mode: 'slow'"),
        ("lines", "const m: Mode =\n  'slow';", "const m: Mode = 'slow'"),
        // Returned.
        ("return", "function g(): Mode {\n  return 'slow';\n}", "return 'slow'"),
        ("return without semicolon", "function g(): Mode {\n  return 'slow'\n}", "return 'slow'"),
        ("function expression", "const g = function (): Mode {\n  return 'slow';\n};", "return 'slow'"),
        ("arrow with a block", "const g = (): Mode => {\n  return 'slow';\n};", "return 'slow'"),
        ("method return", "class C {\n  g(): Mode {\n    return 'slow';\n  }\n}", "return 'slow'"),
        ("getter return", "class C {\n  get g(): Mode {\n    return 'slow';\n  }\n}", "return 'slow'"),
        ("return in an if", "function g(a: boolean): Mode {\n  if (a) {\n    return 'slow';\n  }\n  return 'fast';\n}", "return 'slow'"),
        ("return in a sync function of an async one", "async function h() {\n  const g = (): Mode => {\n    return 'slow';\n  };\n}", "return 'slow'"),
        ("returned object", "interface O { mode: Mode }\nfunction g(): O {\n  return { mode: 'slow' };\n}", "mode: 'slow'"),
        // Compared.
        ("comparison", "function g(m: Mode) {\n  return m === 'slow';\n}", "m === 'slow'"),
        ("not identical", "function g(m: Mode) {\n  if (m !== 'slow') one();\n}", "m !== 'slow'"),
        ("equal", "function g(m: Mode) {\n  return m == 'slow';\n}", "m == 'slow'"),
        ("not equal", "function g(m: Mode) {\n  return m != 'slow';\n}", "m != 'slow'"),
        ("string first", "function g(m: Mode) {\n  return 'slow' === m;\n}", "'slow' === m"),
        ("optional parameter", "function g(m?: Mode) {\n  return m === 'slow';\n}", "m === 'slow'"),
        ("arrow comparison", "const g = (m: Mode) => m === 'slow';", "m === 'slow'"),
        ("async comparison", "async function g(m: Mode) {\n  return m === 'slow';\n}", "m === 'slow'"),
        ("comparison in a nested arrow", "function g(m: Mode, a: string[]) {\n  return a.filter((s) => m === 'slow');\n}", "m === 'slow'"),
        ("for condition", "function g(m: Mode) {\n  for (let i = 0; m === 'slow'; i++) {}\n}", "m === 'slow'"),
        ("narrowed after", "function g(m: Mode) {\n  if (m === 'slow') return;\n  m = 'fast';\n}", "m === 'slow'"),
    ];
    for (name, added, shown) in table {
        let text = importing(added);
        assert_found(name, &[MODE, ("b.ts", ["", "", &text])], "b.ts", shown);
        assert_found(name, &[MODE, ("b.tsx", ["", "", &text])], "b.tsx", shown);
    }
}

#[test]
fn reported_across_files() {
    let shown = "const m: Mode = 'slow'";
    for (name, text, shown) in [
        ("import type", "import type { Mode } from './m';\nconst m: Mode = 'slow';\n", shown),
        ("inline type", "import { type Mode } from './m';\nconst m: Mode = 'slow';\n", shown),
        ("extension", "import { Mode } from './m.js';\nconst m: Mode = 'slow';\n", shown),
        ("alias", "import { Mode as X } from './m';\nconst m: X = 'slow';\n", "const m: X = 'slow'"),
    ] {
        assert_found(name, &[MODE, ("b.ts", ["", "", text])], "b.ts", shown);
    }

    // The function and the interface are in a third file, or beside the alias.
    let lib = "import { Mode } from './m';\nexport function run(m: Mode) {}\n\
               export interface Opts { mode: Mode }\n";
    let call = "import { run } from './lib';\nrun('slow');\n";
    let object = "import { Opts } from './lib';\nconst o: Opts = { mode: 'slow' };\n";
    for (name, text, shown) in [
        ("imported function", call, "run('slow')"),
        ("imported interface", object, "mode: 'slow'"),
    ] {
        let files = [MODE, ("lib.ts", [lib; 3]), ("b.ts", ["", "", text])];
        assert_found(name, &files, "b.ts", shown);
        let tail = lib.split_once('\n').unwrap().1;
        let [base, less] = [M, M_LESS].map(|m| format!("{m}{tail}"));
        let files = [("lib.ts", [&*base, &*less, &*base]), ("b.ts", ["", "", text])];
        assert_found(name, &files, "b.ts", shown);
    }

    let one = "export type Mode = \"fast\";\n";
    let files = [("m.ts", [M, one, M]), ("b.ts", ["", "", B])];
    assert_found("one member left", &files, "b.ts", "const m: Mode = \"slow\"");
    let more = "export type Mode =\n  | \"fast\"\n  | \"auto\"\n  | \"new\";\n";
    let files = [("m.ts", [M, more, M]), ("b.ts", ["", "", B])];
    assert_found("replaced", &files, "b.ts", "const m: Mode = \"slow\"");
}

#[test]
fn long_uses_are_cut() {
    let text = importing(&format!(
        "function g(m: Mode, s: string) {{}}\ng('slow', '{}');",
        "é".repeat(80)
    ));
    let shown = format!("g('slow', '{}…", "é".repeat(49));
    assert_found("long", &[MODE, ("b.ts", ["", "", &text])], "b.ts", &shown);
}

#[test]
fn not_flagged_uses() {
    #[rustfmt::skip]
    let table = [
        // The written type isn't exactly the alias.
        ("string", "const m: string = 'slow';"),
        ("wider union", "const m: Mode | string = 'slow';"),
        ("array", "const m: Mode[] = ['slow'];"),
        ("no annotation", "const m = 'slow';"),
        ("partial interface", "interface O { mode: Mode }\nconst o: Partial<O> = { mode: 'slow' };"),
        ("wider property", "interface O { mode: Mode | 'slow' }\nconst o: O = { mode: 'slow' };"),
        ("another property", "interface O { mode: Mode; s: string }\nconst o: O = { mode: 'fast', s: 'slow' };"),
        ("object type alias", "type O = { mode: Mode | string };\nconst o: O = { mode: 'slow' };"),
        ("wider parameter", "function g(m: Mode | string) {}\ng('slow');"),
        ("another parameter", "function g(m: Mode, s: string) {}\ng('fast', 'slow');"),
        ("rest parameter", "function g(...m: Mode[]) {}\ng('slow');"),
        ("this parameter", "function g(this: Mode, s: string) {}\ng('slow');"),
        // Not a plain literal.
        ("cast", "const m: Mode = 'slow' as Mode;"),
        ("cast alone", "const m = 'slow' as Mode;"),
        ("variable", "const s: any = 'slow';\nconst m: Mode = s;"),
        ("template", "const s = 'slow';\nconst m: Mode = `slow`;"),
        ("case", "function g(m: Mode) {\n  switch (m) {\n    case 'slow':\n      return 1;\n  }\n}"),
        ("comment", "// const m: Mode = 'slow'\nconst m: Mode = 'fast';"),
        // Names that may mean something else.
        ("type parameter", "function g<Mode>(m: Mode) {}\ng('slow');"),
        ("shadowed alias", "function g() {\n  type Mode = string;\n  const m: Mode = 'slow';\n}"),
        ("shadowed function", "function g(m: Mode) {}\nfunction h(g: (s: string) => void) {\n  g('slow');\n}"),
        ("overloaded", "function g(s: string): void;\nfunction g(m: Mode): void {}\ng('slow');"),
        ("method", "function g(m: Mode) {}\nx.g('slow');"),
        ("undeclared function", "g('slow');"),
        ("in a namespace", "namespace N {\n  const m: Mode = 'slow';\n}"),
        // Values this check can't place.
        ("object spread", "interface O { mode: Mode }\nconst o: O = { mode: 'slow', ...rest };"),
        ("computed key", "interface O { mode: Mode }\nconst o: O = { mode: 'slow', [k]: 'fast' };"),
        ("repeated key", "interface O { mode: Mode }\nconst o: O = { mode: 'slow', mode: 'fast' };"),
        ("spread argument", "function g(s: string, m: Mode) {}\ng(...a, 'slow');"),
        ("type arguments", "function g<T>(m: Mode, t: T) {}\ng<number>('slow', 1);"),
        // Returned, where the type isn't exactly the alias.
        ("wider return", "function g(): Mode | string {\n  return 'slow';\n}"),
        ("no return type", "function g() {\n  return 'slow';\n}"),
        ("async promise", "async function g(): Promise<Mode> {\n  return 'slow';\n}"),
        ("async", "async function g(): Mode {\n  return 'slow';\n}"),
        ("async arrow", "const g = async (): Mode => {\n  return 'slow';\n};"),
        ("generator", "function* g(): Mode {\n  return 'slow';\n}"),
        ("generator expression", "const g = function* (): Mode {\n  return 'slow';\n};"),
        ("async method", "class C {\n  async g(): Mode {\n    return 'slow';\n  }\n}"),
        ("generator method", "class C {\n  *g(): Mode {\n    return 'slow';\n  }\n}"),
        ("return in a nested arrow", "function g(): Mode {\n  const h = () => {\n    return 'slow';\n  };\n  return 'fast';\n}"),
        ("return in a nested function", "function g(): Mode {\n  function h() {\n    return 'slow';\n  }\n  return 'fast';\n}"),
        ("return in a nested generator", "function g(): Mode {\n  function* h() {\n    return 'slow';\n  }\n  return 'fast';\n}"),
        ("return in a nested method", "function g(): Mode {\n  const o = { h() { return 'slow'; } };\n  return 'fast';\n}"),
        ("returned cast", "function g(): Mode {\n  return 'slow' as Mode;\n}"),
        ("returned type parameter", "function g<Mode>(): Mode {\n  return 'slow';\n}"),
        ("returned ts-ignore", "function g(): Mode {\n  // @ts-ignore\n  return 'slow';\n}"),
        // Compared, where the variable isn't surely of that type.
        ("wider comparison", "function g(m: Mode | string) {\n  return m === 'slow';\n}"),
        ("shadowed by a const", "function g(m: Mode) {\n  {\n    const m = read();\n    return m === 'slow';\n  }\n}"),
        ("shadowed by a class", "function g(m: Mode) {\n  {\n    class m {}\n    return m === 'slow';\n  }\n}"),
        ("shadowed by a parameter", "function g(m: Mode, a: string[]) {\n  return a.some((m: string) => m === 'slow');\n}"),
        ("shadowed by an untyped parameter", "function g(m: Mode, a: string[]) {\n  return a.some((m) => m === 'slow');\n}"),
        ("shadowed by a bare parameter", "function g(m: Mode, a: string[]) {\n  return a.some(m => m === 'slow');\n}"),
        ("shadowed by a destructured parameter", "function g(m: Mode, a: any[]) {\n  return a.some(({ m }) => m === 'slow');\n}"),
        ("reassigned", "function g(m: Mode) {\n  m = read();\n  return m === 'slow';\n}"),
        ("reassigned by a pattern", "function g(m: Mode) {\n  ({ m } = read());\n  return m === 'slow';\n}"),
        ("narrowed by a return", "function g(m: Mode) {\n  if (m === 'fast') return;\n  return m === 'slow';\n}"),
        ("narrowed by an or", "function g(m: Mode) {\n  return m === 'fast' || m === 'slow';\n}"),
        ("narrowed by a call", "function g(m: Mode) {\n  check(m);\n  return m === 'slow';\n}"),
        ("compared typeof", "function g(m: Mode) {\n  return typeof m === 'slow';\n}"),
        ("compared cast", "function g(m: Mode) {\n  return (m as string) === 'slow';\n}"),
        ("compared property", "function g(m: Mode, o: any) {\n  return o.m === 'slow';\n}"),
        ("compared variable", "function g(m: Mode) {\n  const n = m;\n  return n === 'slow';\n}"),
        ("for increment", "function g(m: Mode) {\n  for (;; m === 'slow') {\n    if (m === 'fast') return;\n  }\n}"),
        ("compared ts-expect-error", "function g(m: Mode) {\n  // @ts-expect-error\n  return m === 'slow';\n}"),
        // Type errors are off.
        ("ts-ignore", "// @ts-ignore\nconst m: Mode = 'slow';"),
        ("ts-expect-error", "// @ts-expect-error later\nconst m: Mode = 'slow';"),
        ("ts-nocheck", "// @ts-nocheck\nconst m: Mode = 'slow';"),
    ];
    for (name, added) in table {
        let text = importing(added);
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
    }
}

#[test]
fn not_flagged_unions() {
    let slow = "export type Mode = 'fast' | 'slow'";
    let two = |tail: &str| format!("{slow}{tail}\n");
    let rest = "type Rest = 'slow' | 'x';\n";
    let array = "const ALL = ['fast', 'slow'] as const;\n";
    #[rustfmt::skip]
    let table = [
        ("from another type", format!("{rest}{slow} | Rest;\n"), format!("{rest}export type Mode = 'fast' | Rest;\n")),
        ("now from another type", two(";"), "export type Mode = 'fast' | Rest;\n".to_string()),
        ("now a string", two(";"), "export type Mode = 'fast' | string;\n".to_string()),
        ("now a template", two(";"), "export type Mode = 'fast' | `s${string}`;\n".to_string()),
        ("now excluded", two(";"), "export type Mode = Exclude<Old, 'x'>;\n".to_string()),
        ("typeof an array", format!("{array}export type Mode = typeof ALL[number];\n"),
            "const ALL = ['fast'] as const;\nexport type Mode = typeof ALL[number];\n".to_string()),
        ("generic", "export type Mode<T = 1> = 'fast' | 'slow';\n".to_string(),
            "export type Mode<T = 1> = 'fast';\n".to_string()),
        ("numbers", two(" | 1;"), "export type Mode = 'fast' | 1;\n".to_string()),
        ("reordered", two(";"), "export type Mode = 'slow' | 'fast';\n".to_string()),
        ("reformatted", two(";"), "export type Mode =\n  | \"fast\"\n  | \"slow\";\n".to_string()),
        ("added", two(";"), two(" | 'auto';")),
        ("another one removed", two(" | 'auto';"), two(";")),
        ("not exported", format!("{};\n", &slow[7..]), "type Mode = 'fast';\n".to_string()),
    ];
    for (name, before, after) in &table {
        assert_silent(name, &[("m.ts", [before, after, before]), ("b.ts", ["", "", B])]);
    }

    // The side that adds the use keeps the string in the merged union.
    let base = "export type Mode =\n  | 'slow'\n  | 'fast'\n  | 'a'\n  | 'b';\n";
    let less = base.replacen("  | 'slow'\n", "", 1);
    let twice = base.replace("  | 'b'", "  | 'b'\n  | 'slow'");
    assert_silent(
        "still in the merge",
        &[("m.ts", [base, &less, &twice]), ("b.ts", ["", "", B])],
    );
}

#[test]
fn not_flagged_across_files() {
    let from = |import: &str| format!("{import}\nconst m: Mode = 'slow';\n");
    for (name, text) in [
        ("package", from("import { Mode } from 'm';")),
        ("path alias", from("import { Mode } from '@/m';")),
        ("default import", from("import Mode from './m';")),
        ("another file", from("import { Mode } from './other';")),
        ("own alias", from("type Mode = 'slow';")),
        ("not imported", from("export {};")),
        (
            "namespace import",
            "import * as m from './m';\nconst x: m.Mode = 'slow';\n".to_string(),
        ),
    ] {
        assert_silent(name, &[MODE, ("b.ts", ["", "", &text])]);
        // Also with that other file in the merge.
        let files = [MODE, ("other.ts", ["", "", M]), ("b.ts", ["", "", &text])];
        assert_silent(name, &files);
    }
    assert_silent(
        "two files of that path",
        &[MODE, ("m/index.ts", [M; 3]), ("b.ts", ["", "", B])],
    );
    let run = "import { Mode } from './m';\nfunction run(m: Mode) {}\n";
    let call = "import { run } from './lib';\nrun('slow');\n";
    assert_silent(
        "function not exported",
        &[MODE, ("lib.ts", [run; 3]), ("b.ts", ["", "", call])],
    );
    let default = run.replace("function", "export default function");
    assert_silent(
        "function exported as default",
        &[MODE, ("lib.ts", [&default; 3]), ("b.ts", ["", "", call])],
    );
    let js = "import { run } from './lib';\nrun('slow');\n";
    let exported = run.replace("function", "export function");
    assert_silent(
        "JavaScript",
        &[MODE, ("lib.ts", [&exported; 3]), ("b.js", ["", "", js])],
    );
}

#[test]
fn one_side_only() {
    assert_silent("both by one side", &[MODE, ("b.ts", ["", B, ""])]);
    // An unrelated edit of the other side, on a line of its own.
    let base = format!("{M}{PAD}const z = 1;\n");
    let ours = format!("{M_LESS}{PAD}const z = 1;\n");
    let theirs = format!("{M}{PAD}const z = 2;\n");
    let unrelated = ("m.ts", [&*base, &*ours, &*theirs]);
    assert_silent("unrelated edit", &[unrelated, ("b.ts", ["", B, ""])]);
    assert_silent("use only", &[("m.ts", [M; 3]), ("b.ts", ["", "", B])]);
    assert_silent("removal only", &[MODE, ("b.ts", [B; 3])]);
    for added in [RETURN, COMPARISON] {
        let text = importing(added);
        assert_silent("both by one side", &[MODE, ("b.ts", ["", &text, ""])]);
        let kept = ("m.ts", [M; 3]);
        assert_silent("use only", &[kept, ("b.ts", ["", "", &text])]);
        assert_silent("removal only", &[MODE, ("b.ts", [&text; 3])]);
    }
}

#[test]
fn already_broken() {
    let edited = format!("{B}{PAD}");
    assert_silent("old use", &[MODE, ("b.ts", [B, B, &edited])]);
    assert_silent("same use on both sides", &[MODE, ("b.ts", ["", B, B])]);
    // One more of a use that the remover left behind.
    let base = format!("{}{PAD}", importing("function g(m: Mode) {}\ng('slow');"));
    let again = format!("{base}g('slow');\n");
    assert_silent("one more", &[MODE, ("b.ts", [&base, &base, &again])]);
    for added in [RETURN, COMPARISON] {
        let text = importing(added);
        let edited = format!("{text}{PAD}");
        assert_silent("old use", &[MODE, ("b.ts", [&text, &text, &edited])]);
        assert_silent("on both sides", &[MODE, ("b.ts", ["", &text, &text])]);
        let renamed = text.replace("function g", "function renamed");
        assert_silent("renamed", &[MODE, ("b.ts", [&text, &text, &renamed])]);
    }
    // Only now is the parameter surely not narrowed, but the use is old.
    let base = importing("function g(m: Mode) {\n  log(m);\n  return m === 'slow';\n}");
    let user = base.replace("  log(m);\n", "");
    assert_silent("mention removed", &[MODE, ("b.ts", [&base, &base, &user])]);
}

#[test]
fn the_remover_fixed_the_old_uses() {
    let base = format!("{}{PAD}", importing("function g(m: Mode) {}\ng('slow');"));
    let fixed = base.replace("g('slow')", "g('fast')");
    let again = format!("{base}g('slow');\n");
    let files = [MODE, ("b.ts", [&*base, &*fixed, &*again])];
    assert_found("fixed", &files, "b.ts", "g('slow')");
    for (added, shown) in [(RETURN, "return 'slow'"), (COMPARISON, "m === 'slow'")] {
        let base = format!("{}{PAD}", importing(added));
        let fixed = base.replace("'slow'", "'fast'");
        let again = format!("{base}{}\n", added.replace("function g", "function h"));
        let files = [MODE, ("b.ts", [&*base, &*fixed, &*again])];
        assert_found("fixed", &files, "b.ts", shown);
    }
}

#[test]
fn no_panic() {
    let texts = [
        "",
        "type Mode = 'é' | 'slow';\nconst m: Mode = 'é';\n",
        "type Mode = 'slow';\nconst m: Mode = 'é';\nfunction g(m: Mode = '') {}\ng('é');\n",
        "type Mode = | 'slow';\nconst m: Mode = ;\ng('slow'",
        "type Mode = '' | '\\'';\ninterface O { : Mode; 1: Mode }\nconst o: O = { 1: 'slow', : 2 };\n",
        "type Mode = ;\nconst m: = 'slow';\nfunction (: Mode) {}\n",
        "type Mode = 'slow' | 'a;\nconst m: Mode = 'slow\n",
        "type Mode = 'slow';\nfunction g(): { return 'slow'",
        "type Mode = 'é' | 'slow';\nreturn 'é'",
        "type Mode = 'slow';\nconst g = (m: Mode) => m ===",
        "type Mode = 'slow';\nfunction g(m: Mode): Mode { return 'slow' === ",
        "type Mode = 'é';\nfunction g(é: Mode): Mode { é === 'é'; return 'é' }\n",
        "interface O {}\nfunction g() {}\ng({ é: 'slow' }, 'é');\nconst o: O = {};\n",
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
