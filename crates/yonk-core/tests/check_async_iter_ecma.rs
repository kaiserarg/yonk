//! A `for..of`, array spread or `Array.from` of `gen()` that one side adds
//! after the other side made `gen` an `async function*`: git merges it clean
//! and it no longer compiles (bead yonk-1lp83.210).
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, breaking, using, merged]`.
type File<'a> = [&'a str; 5];

const SYNC: &str = "export function* gen() { yield 1 }\n";
const ASYNC: &str = "export async function* gen() { yield 1 }\n";
/// `a.ts` made async.
const MADE: File = broke("a.ts", SYNC, ASYNC);
const IMPORT: &str = "import { gen } from \"./a\"\n";
const LOOP: &str = "import { gen } from \"./a\"\nfor (const x of gen()) f(x)\n";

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

/// Exactly one finding in both side orders: `count` uses in `path`.
fn assert_reported(name: &str, files: &[File], path: &str, count: usize) {
    for (side, by, other) in SIDES {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch, // `yonk check` exits 2 on it.
            symbol: "gen".to_string(),
            side: Some(side),
            message: format!(
                "{by} made `gen` an `async function*`, but {other} added {count} `for..of`, \
                 spread or `Array.from` of `gen()` without `for await`"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name}, {side:?}");
    }
}

/// The bead's case, word for word.
const BEAD: [File; 2] = [
    broke(
        "a.ts",
        "export function* gen() { yield 1 }",
        "export async function* gen() { yield 1 }",
    ),
    used(
        "b.ts",
        "import { gen } from \"./a\"\nexport const z = gen",
        "import { gen } from \"./a\"\nexport const z = gen\nexport function u() { let s = 0; for (const x of gen()) s += x; return s }",
    ),
];

#[test]
fn reports_the_bead_s_case() {
    assert_reported("bead", &BEAD, "b.ts", 1);
}

#[test]
fn reports_each_kind_of_use() {
    for (name, code, count) in [
        ("for..of", "for (const x of gen()) f(x)", 1),
        ("for..of without a declaration", "let x; for (x of gen()) f(x)", 1),
        ("spread", "export const l = [...gen()]", 1),
        ("spread beside others", "export const l = [0, ...(gen()), 2]", 1),
        ("Array.from", "export const l = Array.from(gen())", 1),
        ("Array.from with a function", "export const l = Array.from(gen(), f)", 1),
        ("Array.from after a comment", "export const l = Array.from(/* all */ gen())", 1),
        ("two uses", "for (const x of gen()) f(x)\nexport const l = [...gen()]", 2),
        ("beside a for await", "for await (const x of gen()) f(x)\nexport const l = [...gen()]", 1),
        (
            "beside harmless mentions",
            "export { gen }\nexport const o = { gen, a: gen, b: [gen] }\nexport type G = typeof gen\nf(gen)\nfor (const x of gen()) f(x)",
            1,
        ),
    ] {
        let user = format!("{IMPORT}{code}\n");
        assert_reported(name, &[MADE, used("b.ts", "", &user)], "b.ts", count);
        assert_reported(name, &[MADE, used("b.ts", IMPORT, &user)], "b.ts", count);
    }
}

#[test]
fn reports_other_forms_of_the_generator_and_its_import() {
    assert_reported(
        "aliased import",
        &[
            MADE,
            used("src/b.ts", "", "import { gen as g } from \"../a\"\nfor (const x of g()) f(x)\n"),
        ],
        "src/b.ts",
        1,
    );
    assert_reported("tsx", &[MADE, used("b.tsx", "", LOOP)], "b.tsx", 1);
    assert_reported(
        "js",
        &[broke("a.js", SYNC, ASYNC), used("b.js", "", LOOP)],
        "b.js",
        1,
    );
    for (name, before) in [
        ("const", "export const gen = function* () { yield 1 }\n"),
        ("export clause", "function* gen() { yield 1 }\nexport { gen }\n"),
        ("leading comment", "/** All of them. */\nexport function* gen() { yield 1 }\n"),
        ("return type", "export function* gen(): any { yield 1 }\n"),
    ] {
        let after = before.replace("function*", "async function*");
        assert_reported(
            name,
            &[broke("a.ts", before, &after), used("b.ts", "", LOOP)],
            "b.ts",
            1,
        );
    }
    for before in [SYNC, "function* gen() { yield 1 }\n"] {
        let after = before.replace("function*", "async function*");
        let with = |head: &str| format!("{head}\nexport const z = 1\n\nfor (const x of gen()) f(x)\n");
        let bare = |head: &str| format!("{head}\nexport const z = 1\n");
        assert_reported(
            "the declaring file",
            &[["a.ts", &bare(before), &bare(&after), &with(before), &with(&after)]],
            "a.ts",
            1,
        );
    }
    assert_reported(
        "index file",
        &[broke("a/index.ts", SYNC, ASYNC), used("b.ts", "", LOOP)],
        "b.ts",
        1,
    );
}

#[test]
fn for_await_is_silent() {
    let user = format!("{IMPORT}export async function u() {{ for await (const x of gen()) f(x) }}\n");
    assert_silent("for await", &[MADE, used("b.ts", "", &user)]);
}

#[test]
fn a_function_that_was_no_generator_is_silent() {
    for (name, before) in [
        ("function", "export function gen() { return [1] }\n"),
        ("arrow function", "export const gen = () => [1]\n"),
        ("absent", "export const z = 1\n"),
    ] {
        assert_silent(name, &[broke("a.ts", before, ASYNC), used("b.ts", "", LOOP)]);
    }
}

#[test]
fn a_shadowed_name_is_silent() {
    for (name, code) in [
        ("parameter", "function u(gen: any) { for (const x of gen()) f(x) }"),
        ("arrow parameter", "const u = (gen) => [...gen()]"),
        ("bare arrow parameter", "const u = gen => [...gen()]"),
        ("local", "function u() { const gen = g; for (const x of gen()) f(x) }"),
        ("local function", "function u() { function gen() { return [1] } return [...gen()] }"),
        ("local class", "function u() { class gen {} return [...gen()] }"),
        ("loop variable", "for (const gen of all) for (const x of gen()) f(x)"),
        ("destructured", "function u(o: any) { const { gen } = o; return [...gen()] }"),
        ("destructured under a new name", "function u(o: any) { const { a: gen } = o; return [...gen()] }"),
        ("destructured array", "function u(o: any) { const [gen] = o; return [...gen()] }"),
        ("catch", "try { f() } catch (gen) { f([...gen()]) }"),
    ] {
        let user = format!("{IMPORT}{code}\n");
        assert_silent(name, &[MADE, used("b.ts", "", &user)]);
    }
}

#[test]
fn a_use_that_is_not_surely_broken_is_silent() {
    for (name, code) in [
        ("for..in", "for (const x in gen()) f(x)"),
        ("object spread", "export const o = { ...gen() }"),
        ("argument spread", "f(...gen())"),
        ("fromAsync", "export const l = Array.fromAsync(gen())"),
        ("second argument", "export const l = Array.from([1], gen())"),
        ("other from", "export const l = Buffer.from(gen())"),
        ("optional call", "for (const x of gen?.()) f(x)"),
        ("optional Array", "export const l = Array?.from(gen())"),
        ("cast", "for (const x of gen() as any) f(x)"),
        ("not called", "for (const x of gen) f(x)"),
        ("template", "export const l = [...gen`a`]"),
        ("wrapped", "for (const x of g(gen())) f(x)"),
        ("the body of the loop", "for (const x of all) gen()"),
        ("own Array", "class Array { static from(x: any) { return x } }\nexport const l = Array.from(gen())"),
        ("imported Array", "import { Array } from \"effect\"\nexport const l = Array.from(gen())"),
        ("ts-ignore", "// @ts-ignore\nfor (const x of gen()) f(x)"),
        ("ts-expect-error", "// @ts-expect-error\nfor (const x of gen()) f(x)"),
        ("ts-nocheck", "// @ts-nocheck\nfor (const x of gen()) f(x)"),
        ("mock", "vi.mock(\"./a\")\nfor (const x of gen()) f(x)"),
        ("comment", "// for (const x of gen()) f(x)"),
    ] {
        let user = format!("{IMPORT}{code}\n");
        assert_silent(name, &[MADE, used("b.ts", "", &user)]);
    }
}

#[test]
fn an_import_that_may_be_another_function_is_silent() {
    for (name, user) in [
        ("other module", LOOP.replace("./a", "./other")),
        ("package", LOOP.replace("./a", "a")),
        ("type import", LOOP.replace("import {", "import type {")),
        ("type specifier", LOOP.replace("{ gen }", "{ type gen }")),
        ("other name", LOOP.replace("{ gen }", "{ other as gen }")),
        ("second import", format!("import gen from \"./other\"\n{LOOP}")),
        ("no import", "for (const x of gen()) f(x)\n".to_string()),
    ] {
        assert_silent(name, &[MADE, used("b.ts", "", &user)]);
    }
    assert_silent(
        "two files the import may name",
        &[MADE, used("a/index.ts", "", "export const z = 1\n"), used("b.ts", "", LOOP)],
    );
}

#[test]
fn an_unclear_generator_is_silent() {
    for (name, before) in [
        ("not exported", "function* gen() { yield 1 }\nexport const z = 1\n"),
        ("exported under another name", "function* gen() { yield 1 }\nexport { gen as g }\n"),
        ("default export", "export default function* gen() { yield 1 }\n"),
        (
            "overloads",
            "export function gen(a: string): any\nexport function gen(a: number): any\nexport function* gen(a: any): any { yield 1 }\n",
        ),
        ("typed const", "export const gen: G = function* () { yield 1 }\n"),
    ] {
        let after = before.replace("function*", "async function*");
        assert_silent(name, &[broke("a.ts", before, &after), used("b.ts", "", LOOP)]);
    }
}

#[test]
fn a_one_sided_merge_is_silent() {
    let [[a, sync, made, ..], [b, before, _, after, _]] = BEAD;
    assert_silent("async only", &[broke(a, sync, made), broke(b, before, before)]);
    assert_silent("loop only", &[used(a, sync, sync), used(b, before, after)]);
    assert_silent("both on one side", &[broke(a, sync, made), broke(b, before, after)]);
}

#[test]
fn a_merge_that_was_already_broken_is_silent() {
    let body = ASYNC.replace('1', "2");
    assert_silent("async in base", &[broke("a.ts", ASYNC, &body), used("b.ts", "", LOOP)]);
    assert_silent(
        "async on both sides",
        &[["a.ts", SYNC, ASYNC, ASYNC, ASYNC], used("b.ts", "", LOOP)],
    );
    let more = format!("{LOOP}export const more = 1\n");
    assert_silent("loop in base", &[MADE, used("b.ts", LOOP, &more)]);
    assert_silent("loop on both sides", &[MADE, ["b.ts", IMPORT, LOOP, &more, &more]]);
}

#[test]
fn a_use_that_only_moved_is_silent() {
    let tail = "export const z = 1\n";
    assert_silent(
        "within a file",
        &[
            MADE,
            used(
                "b.ts",
                &format!("{LOOP}{tail}"),
                &format!("{IMPORT}{tail}for (const x of gen()) f(x)\n"),
            ),
        ],
    );
    assert_silent(
        "between files",
        &[MADE, used("b.ts", LOOP, tail), used("c.ts", "", LOOP)],
    );
    let ignored = LOOP.replace("for", "// @ts-ignore\nfor");
    assert_silent(
        "out of a file that can't be judged",
        &[MADE, used("b.ts", &ignored, tail), used("c.ts", "", LOOP)],
    );
    assert_silent(
        "from another form",
        &[MADE, used("b.ts", LOOP, &format!("{IMPORT}f([...gen()])\n"))],
    );
    assert_silent(
        "from a namespace",
        &[
            MADE,
            used("b.ts", "import * as a from \"./a\"\nf([...a.gen()])\n", &format!("{IMPORT}f([...gen()])\n")),
        ],
    );
    assert_silent(
        "from a barrel file",
        &[MADE, used("b.ts", &LOOP.replace("./a", "./all"), LOOP)],
    );
}

/// The unchanged files of a repository.
struct Repo<'a>(&'a [&'a str]);

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let has = |p: &String| self.0.contains(&p.as_str());
        paths
            .iter()
            .map(|p| has(p).then(|| SYNC.to_string()))
            .collect()
    }
}

/// `./a` is `a.ts` if there is one, not `a/index.ts`.
#[test]
fn an_unchanged_file_that_wins_over_the_index_is_silent() {
    let files = [broke("a/index.ts", SYNC, ASYNC), used("b.ts", "", LOOP)];
    for (side, _, _) in SIDES {
        let count = |repo: &[&str]| check_merge_in(&versions(&files, side), &Repo(repo)).len();
        assert_eq!(count(&["a.ts"]), 0, "{side:?}");
        assert_eq!(count(&["c.ts"]), 1, "{side:?}");
    }
}

/// The use may have moved out of a file that this version of Yonk can't read.
#[test]
fn a_name_in_a_file_that_is_not_analyzed_is_silent() {
    let vue = "<script>\nimport { gen } from './a'\n</script>\n";
    for (text, want) in [(vue, 0), ("<script></script>\n", 1)] {
        let files = [
            MADE,
            used("b.ts", "", LOOP),
            used("c.vue", "<template />\n", text),
        ];
        for (side, _, _) in SIDES {
            let found = check_merge(&versions(&files, side));
            assert_eq!(found.len(), want, "{side:?}: {found:#?}");
        }
    }
}
