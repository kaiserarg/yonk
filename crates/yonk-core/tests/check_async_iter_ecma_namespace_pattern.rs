//! `for (const x of a.gen())` through `import * as a`, and `const [x] = gen()`,
//! that one side adds after the other side made `gen` an `async function*`: git
//! merges it clean and it no longer compiles (bead yonk-1lp83.294).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const SYNC: &str = "export function* gen() { yield 1 }\n";
const ASYNC: &str = "export async function* gen() { yield 1 }\n";
/// `a.ts` made async.
const MADE: File = broke("a.ts", SYNC, ASYNC);
const IMPORT: &str = "import { gen } from \"./a\"\n";
const SPACE: &str = "import * as a from \"./a\"\n";
/// The two new forms, each as a file with its import.
const LOOP: &str = "import * as a from \"./a\"\nfor (const x of a.gen()) f(x)\n";
const PATTERN: &str = "import { gen } from \"./a\"\nconst [x] = gen()\n";

/// A file only the breaking side changed.
const fn broke<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn used<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn assert_parses(name: &str, path: &str, src: &str) {
    let grammar = if path.ends_with(".ts") {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT
    } else {
        tree_sitter_typescript::LANGUAGE_TSX
    };
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&grammar.into())
        .expect("the grammar loads");
    let tree = parser.parse(src, None).expect("a tree");
    assert!(!tree.root_node().has_error(), "{name}: {path}\n{src}");
}

fn versions<'a>(files: &[File<'a>], breaking: MergeSide) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&[path, base, breaking_text, using, merged]| {
            let (ours, theirs) = match breaking {
                MergeSide::Ours => (breaking_text, using),
                MergeSide::Theirs => (using, breaking_text),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect()
}

/// Every finding of the merge, `breaking` being the side given.
fn findings(name: &str, files: &[File], breaking: MergeSide) -> Vec<Finding> {
    for [path, texts @ ..] in files {
        for text in texts {
            assert_parses(name, path, text);
        }
    }
    check_merge(&versions(files, breaking))
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(findings(name, files, side), [], "{name}, {side:?}");
    }
}

const PLAIN_FORMS: &str = "`for..of`, spread or `Array.from`";
const PATTERN_FORMS: &str = "`for..of`, spread, `Array.from` or array pattern";

/// Exactly one finding in both side orders: `count` uses in `path`, described
/// as `forms`.
fn assert_reported(name: &str, files: &[File], path: &str, count: usize, forms: &str) {
    for (side, by, other) in SIDES {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch, // `yonk check` exits 2 on it.
            symbol: "gen".to_string(),
            side: Some(side),
            message: format!(
                "{by} made `gen` an `async function*`, but {other} added {count} {forms} of \
                 `gen()` without `for await`"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name}, {side:?}");
    }
}

/// `a.ts` made async, and `b.ts` with `head` before and `head` and `code` after.
fn assert_code_silent(name: &str, head: &str, code: &str) {
    let user = format!("{head}{code}\n");
    assert_silent(name, &[MADE, used("b.ts", "", &user)]);
    assert_silent(name, &[MADE, used("b.ts", head, &user)]);
}

const BEAD_A: File = broke(
    "a.ts",
    "export function* gen() {\n  yield 1;\n}\n",
    "export async function* gen() {\n  yield 1;\n}\n",
);
const BEAD_Z: &str = "export function z(): number {\n  return 0;\n}\n";

#[test]
fn reports_the_bead_s_cases() {
    let space = format!(
        "import * as a from \"./a\";\n\n{BEAD_Z}\nexport function f() {{\n  for (const x of a.gen()) console.log(x);\n}}\n"
    );
    assert_reported("namespace", &[BEAD_A, used("b.ts", BEAD_Z, &space)], "b.ts", 1, PLAIN_FORMS);
    let pattern = format!(
        "import {{ gen }} from \"./a\";\n\n{BEAD_Z}\nexport function f() {{\n  const [x] = gen();\n  return x;\n}}\n"
    );
    assert_reported("pattern", &[BEAD_A, used("b.ts", BEAD_Z, &pattern)], "b.ts", 1, PATTERN_FORMS);
}

#[test]
fn reports_each_form() {
    for (name, head, code, count, forms) in [
        ("spread", SPACE, "export const l = [...a.gen()]", 1, PLAIN_FORMS),
        ("Array.from", SPACE, "export const l = Array.from(a.gen())", 1, PLAIN_FORMS),
        ("parentheses", SPACE, "for (const x of (a).gen()) f(x)", 1, PLAIN_FORMS),
        ("namespace pattern", SPACE, "const [x] = a.gen()", 1, PATTERN_FORMS),
        ("let", IMPORT, "let [x] = gen()", 1, PATTERN_FORMS),
        ("exported", IMPORT, "export const [x] = gen()", 1, PATTERN_FORMS),
        ("rest", IMPORT, "const [x, ...rest] = (gen())", 1, PATTERN_FORMS),
        ("two forms", IMPORT, "const [x] = gen()\nf([...gen()])", 2, PATTERN_FORMS),
        (
            "other uses of the namespace",
            SPACE,
            "let t: a.T\ntype G = typeof a.gen\nf(a.z, a.gen)\nfor (const x of a.gen()) f(x)",
            1,
            PLAIN_FORMS,
        ),
        (
            "beside a default import",
            "import d, * as a from \"./a\"\n",
            "for (const x of a.gen()) f(x)",
            1,
            PLAIN_FORMS,
        ),
        (
            "after a comment",
            "import * as /* all */ a from \"./a\"\n",
            "for (const x of a.gen()) f(x)",
            1,
            PLAIN_FORMS,
        ),
        (
            "both imports",
            "import { gen } from \"./a\"\nimport * as a from \"./a\"\n",
            "f([...a.gen()], [...gen()])",
            2,
            PLAIN_FORMS,
        ),
    ] {
        let user = format!("{head}{code}\n");
        assert_reported(name, &[MADE, used("b.ts", "", &user)], "b.ts", count, forms);
        assert_reported(name, &[MADE, used("b.ts", head, &user)], "b.ts", count, forms);
    }
}

#[test]
fn reports_in_javascript_and_in_the_declaring_file() {
    let made = broke("a.js", SYNC, ASYNC);
    assert_reported("js", &[made, used("b.js", "", LOOP)], "b.js", 1, PLAIN_FORMS);
    assert_reported("js pattern", &[made, used("b.js", "", PATTERN)], "b.js", 1, PATTERN_FORMS);
    let with = |head: &str| format!("{head}\nexport const z = 1\n\nconst [x] = gen()\n");
    let bare = |head: &str| format!("{head}\nexport const z = 1\n");
    assert_reported(
        "declaring file",
        &[["a.ts", &bare(SYNC), &bare(ASYNC), &with(SYNC), &with(ASYNC)]],
        "a.ts",
        1,
        PATTERN_FORMS,
    );
}

#[test]
fn for_await_and_object_spread_are_silent() {
    for (name, head, code) in [
        ("for await", SPACE, "for await (const x of a.gen()) f(x)"),
        ("for await with a pattern", IMPORT, "for await (const [x] of gen()) f(x)"),
        ("object spread", IMPORT, "export const o = { ...gen() }"),
        ("namespace object spread", SPACE, "export const o = { ...a.gen() }"),
    ] {
        assert_code_silent(name, head, code);
    }
}

#[test]
fn a_namespace_that_is_bound_again_is_silent() {
    for (name, code) in [
        ("parameter", "function u(a: any) { for (const x of a.gen()) f(x) }"),
        ("arrow parameter", "const u = a => [...a.gen()]"),
        ("local", "function u() { const a = o; const [x] = a.gen() }"),
        ("loop variable", "for (const a of all) for (const x of a.gen()) f(x)"),
        ("destructured", "function u(o: any) { const { a } = o; return [...a.gen()] }"),
        ("destructured array", "function u(o: any) { const [a] = o; return [...a.gen()] }"),
        ("catch", "try { f() } catch (a) { f([...a.gen()]) }"),
        ("local class", "function u() { class a {} return [...a.gen()] }"),
        ("second import", "import a from \"./other\"\nf([...a.gen()])"),
        ("second namespace", "import * as a from \"./other\"\nf([...a.gen()])"),
    ] {
        assert_code_silent(name, SPACE, code);
    }
}

#[test]
fn a_generator_name_that_is_bound_again_is_silent() {
    for (name, head, code) in [
        ("parameter", IMPORT, "function u(gen: any) { const [x] = gen() }"),
        ("local", IMPORT, "function u() { const gen = g; const [x] = gen() }"),
        ("namespace and parameter", SPACE, "function u(gen: any) { for (const x of a.gen()) f(x) }"),
        ("namespace and local", SPACE, "function u() { const gen = g; for (const x of a.gen()) f(x) }"),
        ("namespace and function", SPACE, "function gen() {}\nfor (const x of a.gen()) f(x)"),
        ("namespace and pattern", SPACE, "const { gen } = o\nfor (const x of a.gen()) f(x)"),
    ] {
        assert_code_silent(name, head, code);
    }
}

#[test]
fn a_barrel_file_is_silent() {
    let barrel = "export * from \"./a\"\nexport * from \"./c\"\n";
    let index = ["index.ts", barrel, barrel, barrel, barrel];
    for (name, user) in [("namespace", LOOP), ("pattern", PATTERN)] {
        let user = user.replace("./a", "./index");
        assert_silent(name, &[MADE, index, used("b.ts", "", &user)]);
        assert_silent(name, &[MADE, used("index.ts", "", barrel), used("b.ts", "", &user)]);
    }
}

#[test]
fn a_doubt_is_silent() {
    for (name, head, code) in [
        ("type import", "import type * as a from \"./a\"\n", "for (const x of a.gen()) f(x)"),
        ("other module", "import * as a from \"./other\"\n", "for (const x of a.gen()) f(x)"),
        ("other member", SPACE, "for (const x of a.b.gen()) f(x)"),
        ("optional member", SPACE, "for (const x of a?.gen()) f(x)"),
        ("optional call", SPACE, "for (const x of a.gen?.()) f(x)"),
        ("subscript", SPACE, "for (const x of a[\"gen\"]()) f(x)"),
        ("passed on", SPACE, "stub(a, \"gen\")\nfor (const x of a.gen()) f(x)"),
        ("stored", SPACE, "const o = { a }\nfor (const x of a.gen()) f(x)"),
        ("assigned", SPACE, "a.gen = g\nfor (const x of a.gen()) f(x)"),
        ("mock", SPACE, "vi.mock(\"./a\")\nfor (const x of a.gen()) f(x)"),
        ("ts-ignore", SPACE, "// @ts-ignore\nfor (const x of a.gen()) f(x)"),
        ("ts-ignore on a pattern", IMPORT, "// @ts-ignore\nconst [x] = gen()"),
        ("typed pattern", IMPORT, "const [x]: any = gen()"),
        ("object pattern", IMPORT, "const { x } = gen()"),
        ("no pattern", IMPORT, "const x = gen()"),
        ("await", IMPORT, "const [x] = await gen()"),
        ("cast", IMPORT, "const [x] = gen() as any"),
        ("wrapped", IMPORT, "const [x] = g(gen())"),
        ("default in a pattern", IMPORT, "const [x = gen()] = all"),
    ] {
        assert_code_silent(name, head, code);
    }
    for (name, user) in [("namespace", LOOP), ("pattern", PATTERN)] {
        let private = |head: &str| format!("{}export const z = 1\n", head.replace("export ", ""));
        assert_silent(
            name,
            &[broke("a.ts", &private(SYNC), &private(ASYNC)), used("b.ts", "", user)],
        );
        assert_silent(
            name,
            &[MADE, used("a/index.ts", "", "export const z = 1\n"), used("b.ts", "", user)],
        );
    }
}

#[test]
fn a_one_sided_or_already_broken_merge_is_silent() {
    let body = ASYNC.replace('1', "2");
    for (head, user) in [(SPACE, LOOP), (IMPORT, PATTERN)] {
        let more = format!("{user}export const more = 1\n");
        for (name, files) in [
            ("async only", [MADE, broke("b.ts", head, head)]),
            ("use only", [used("a.ts", SYNC, SYNC), used("b.ts", head, user)]),
            ("both on one side", [MADE, broke("b.ts", head, user)]),
            ("async in base", [broke("a.ts", ASYNC, &body), used("b.ts", head, user)]),
            ("use in base", [MADE, used("b.ts", user, &more)]),
            ("use on both sides", [MADE, ["b.ts", head, user, &more, &more]]),
        ] {
            assert_silent(&format!("{name}: {user}"), &files);
        }
    }
}

#[test]
fn a_use_that_only_moved_or_changed_form_is_silent() {
    for user in [LOOP, PATTERN] {
        assert_silent("between files", &[MADE, used("b.ts", user, ""), used("c.ts", "", user)]);
    }
    let named = format!("{IMPORT}for (const x of gen()) f(x)\n");
    let spread = format!("{IMPORT}f([...gen()])\n");
    for (name, before, after) in [
        ("to a namespace", named.as_str(), LOOP),
        ("from a namespace", LOOP, named.as_str()),
        ("to a pattern", spread.as_str(), PATTERN),
        ("from a pattern", PATTERN, spread.as_str()),
    ] {
        assert_silent(name, &[MADE, used("b.ts", before, after)]);
    }
}
