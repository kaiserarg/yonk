//! A read `a.run` through `import * as a`, or a re-export `export { run } from`,
//! that one side adds of a name the other side moved out of that module: git
//! merges it clean and it no longer resolves (bead yonk-1lp83.265).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, removing, using, merged]`.
type File<'a> = [&'a str; 5];

const HOME: &str = "export function run(): number {\n  return 1;\n}\nexport const other = 1;\n";
const LEFT: &str = "export const other = 1;\n";
const C: &str = "export const q = 1;\n";
const C_MOVED: &str = "export const q = 1;\nexport function run(): number {\n  return 1;\n}\n";
const B: &str = "export function z(): number {\n  return 0;\n}\n";
const READ: &str =
    "import * as a from \"./a\";\nexport function z(): number {\n  return 0;\n}\nexport const y = a.run();\n";
const REEXPORT: &str =
    "export function z(): number {\n  return 0;\n}\nexport { run } from \"./a\";\n";

const JS_HOME: &str = "export function run() {\n  return 1;\n}\nexport const other = 1;\n";
const JS_C: &str = "export function run() {\n  return 1;\n}\n";

/// A file only the removing side changed.
const fn removed<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn added<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

/// A file neither side changed.
const fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    [path, text, text, text, text]
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// Every finding of the merge, `removing` being the side given.
fn findings(files: &[File], removing: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&[path, base, removing_text, using, merged]| {
            let (ours, theirs) = match removing {
                MergeSide::Ours => (removing_text, using),
                MergeSide::Theirs => (using, removing_text),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(findings(files, side), [], "{name}, {side:?}");
    }
}

/// `run` moves from `a.ts` to `c.ts`, and the other side turns `b.ts` into `user`.
fn moved(user: &str) -> Vec<File<'_>> {
    vec![
        removed("a.ts", HOME, LEFT),
        added("b.ts", B, user),
        removed("c.ts", C, C_MOVED),
    ]
}

/// The same with a home and an importer at these paths.
fn moved_js<'a>(home: &'a str, importer: &'a str, user: &'a str) -> Vec<File<'a>> {
    vec![
        removed(home, JS_HOME, LEFT),
        added(importer, "", user),
        removed("c.js", "", JS_C),
    ]
}

const MOVED: &str = "BY moved `run` out of `a.ts`, but OTHER added ";

/// The merges with one finding: a name, the files, the importer, the symbol,
/// and the message for the sides `BY` and `OTHER`.
fn positives() -> Vec<(&'static str, Vec<File<'static>>, &'static str, String)> {
    let read = format!("{MOVED}a read `a.run` of it from there");
    let reexport = format!("{MOVED}a re-export of it from there");
    let type_home = "export type T = number;\nexport const other = 1;\n";
    let type_c = "export const q = 1;\nexport type T = number;\n";
    let types = |user| {
        vec![
            removed("a.ts", type_home, LEFT),
            added("b.ts", B, user),
            removed("c.ts", C, type_c),
        ]
    };
    let unexported = "function run(): number {\n  return 1;\n}\nexport const other = run();\n";
    let made_default =
        "export default function run(): number {\n  return 1;\n}\nexport const other = 1;\n";
    let js_read = "import * as a from \"./a.js\";\nexport const y = a.run();\n";
    vec![
        ("ts-moved-namespace", moved(READ), "run", read.clone()),
        ("ts-moved-reexport", moved(REEXPORT), "run", reexport.clone()),
        (
            "renamed re-export",
            moved("export { run as go } from \"./a\";\n"),
            "run",
            reexport.clone(),
        ),
        (
            "type re-export",
            types("export type { T } from \"./a\";\n"),
            "T",
            reexport.replace("run", "T"),
        ),
        (
            "type read",
            types("import type * as a from \"./a\";\nexport type U = a.T;\n"),
            "T",
            read.replace("run", "T"),
        ),
        (
            "tested in TypeScript",
            moved("import * as a from \"./a\";\nexport let y = 0;\nif (a.run) y = 1;\n"),
            "run",
            read.clone(),
        ),
        (
            "the namespace was there",
            vec![
                removed("a.ts", HOME, LEFT),
                added(
                    "b.ts",
                    "import * as a from \"./a\";\nexport const y = a.other;\n",
                    "import * as a from \"./a\";\nexport const y = a.other + a.run();\n",
                ),
                removed("c.ts", C, C_MOVED),
            ],
            "run",
            read.clone(),
        ),
        (
            "names that are not the namespace",
            moved(
                "import * as a from \"./a\";\n// a\nconst o = { a: 1, s: \"a\" };\n\
                 export const y = a.run() + o.a;\n",
            ),
            "run",
            read.clone(),
        ),
        (
            "with a default import",
            vec![
                removed(
                    "a.ts",
                    "export function run() {}\nexport default 1;\n",
                    "export default 1;\n",
                ),
                added("b.ts", "", "import d, * as a from \"./a\";\nexport const y = [d, a.run()];\n"),
                removed("c.ts", C, "export const q = 1;\nexport function run() {}\n"),
            ],
            "run",
            read.clone(),
        ),
        (
            "component",
            vec![
                removed("a.ts", HOME, LEFT),
                added(
                    "b.tsx",
                    "",
                    "import * as a from \"./a\";\nexport const y = <a.run />;\n",
                ),
                removed("c.ts", C, C_MOVED),
            ],
            "run",
            read.clone(),
        ),
        (
            "JavaScript",
            moved_js("a.js", "b.js", js_read),
            "run",
            read.replace("a.ts", "a.js"),
        ),
        (
            "the export keyword is gone, read",
            vec![removed("a.ts", HOME, unexported), added("b.ts", B, READ)],
            "run",
            "BY stopped exporting `run` from `a.ts`, but OTHER added a read `a.run` of it".into(),
        ),
        (
            "the export keyword is gone, re-export",
            vec![removed("a.ts", HOME, unexported), added("b.ts", B, REEXPORT)],
            "run",
            "BY stopped exporting `run` from `a.ts`, but OTHER added a re-export of it".into(),
        ),
        (
            "made the default export, read",
            vec![removed("a.ts", HOME, made_default), added("b.ts", B, READ)],
            "run",
            "BY made the named export `run` of `a.ts` its default export, but OTHER added a read \
             `a.run` of it from there"
                .into(),
        ),
        (
            "made the default export, re-export",
            vec![removed("a.ts", HOME, made_default), added("b.ts", B, REEXPORT)],
            "run",
            "BY made the named export `run` of `a.ts` its default export, but OTHER added a named \
             re-export of it from there"
                .into(),
        ),
        (
            "the default made a named export, re-export",
            vec![
                removed("a.ts", made_default, HOME),
                added("b.ts", B, "export { default as go } from \"./a\";\n"),
            ],
            "run",
            "BY removed the default export of `a.ts`, which is now the named export `run`, but \
             OTHER added a default re-export of it from there"
                .into(),
        ),
        (
            "index file, read",
            vec![
                removed("a/index.ts", HOME, LEFT),
                added("b.ts", B, READ),
                removed("c.ts", C, C_MOVED),
            ],
            "run",
            read.replace("a.ts", "a/index.ts"),
        ),
        (
            "index file, re-export",
            vec![
                removed("a/index.ts", HOME, LEFT),
                added("b.ts", B, REEXPORT),
                removed("c.ts", C, C_MOVED),
            ],
            "run",
            reexport.replace("a.ts", "a/index.ts"),
        ),
    ]
}

#[test]
fn reports_the_read_or_re_export_from_the_old_place() {
    for (name, files, symbol, message) in positives() {
        let importer = files[1][0];
        for (side, by, other) in SIDES {
            let want = Finding {
                path: Some(importer.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(side),
                message: message.replace("BY", by).replace("OTHER", other),
            };
            assert_eq!(findings(&files, side), [want], "{name}, {side:?}");
        }
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for (name, files, ..) in positives() {
        let only_removing: Vec<File> = files
            .iter()
            .map(|&[path, base, removing, _, _]| [path, base, removing, base, removing])
            .collect();
        let only_using: Vec<File> = files
            .iter()
            .map(|&[path, base, _, using, _]| [path, base, base, using, using])
            .collect();
        assert_silent(&format!("{name}: removing side only"), &only_removing);
        assert_silent(&format!("{name}: using side only"), &only_using);
    }
}

#[test]
fn what_was_already_broken_is_silent() {
    let (home, c) = (removed("a.ts", HOME, LEFT), removed("c.ts", C, C_MOVED));
    for user in [READ, REEXPORT] {
        assert_silent(
            "the using side lacks the name too",
            &[["a.ts", HOME, LEFT, LEFT, LEFT], c, added("b.ts", B, user)],
        );
        let edited = format!("{user}export const more = 1;\n");
        assert_silent("it is in base", &[home, c, added("b.ts", user, &edited)]);
        for elsewhere in [READ, REEXPORT, "import { run } from \"./a\";\nrun();\n"] {
            assert_silent(
                "the removing side still takes it from there",
                &[home, c, same("d.ts", elsewhere), added("b.ts", B, user)],
            );
        }
    }
}

#[test]
fn a_home_that_passes_the_name_on_or_may_is_silent() {
    for (name, after) in [
        ("export star", "export * from \"./c\";\nexport const other = 1;\n"),
        ("export from", "export { run } from \"./c\";\nexport const other = 1;\n"),
        ("import and export", "import { run } from \"./c\";\nexport { run };\n"),
        ("export equals", "const all = { run: 1 };\nexport = all;\n"),
        ("CommonJS", "export const other = 1;\nmodule.exports.run = 1;\n"),
        ("syntax error", "export const other = 1;\nexport const = ;\n"),
    ] {
        for user in [READ, REEXPORT] {
            assert_silent(
                name,
                &[
                    removed("a.ts", HOME, after),
                    added("b.ts", B, user),
                    removed("c.ts", C, C_MOVED),
                ],
            );
        }
    }
}

#[test]
fn a_namespace_that_is_shadowed_or_used_otherwise_is_silent() {
    for (name, code) in [
        ("parameter", "export const y = (a: any) => a.run();"),
        ("read and parameter", "export const y = a.run();\nexport const w = (a: any) => a.run();"),
        ("local", "export function y() {\n  const a = make();\n  return a.run();\n}"),
        ("used as a whole", "f(a);\nexport const y = a.run();"),
        ("in an object", "export const all = { a };\nexport const y = a.run();"),
        ("exported", "export { a };\nexport const y = a.run();"),
        ("string key", "export const y = a[\"run\"]();"),
        ("computed key", "export const y = a[k];\nexport const w = a.run();"),
        ("destructured", "export const { run } = a;"),
        ("cast", "export const y = (a as any).run();"),
        ("assigned", "a.run = () => 2;\nexport const y = a.run();"),
        ("ts-ignore", "// @ts-ignore\nexport const y = a.run();"),
        ("ts-expect-error", "// @ts-expect-error moved\nexport const y = a.run();"),
        ("mock", "jest.mock(\"./a\", () => ({ run: () => 2 }));\nexport const y = a.run();"),
        ("another member", "export const y = a.other;"),
        ("only a comment", "// run\nexport const y = a.other;"),
    ] {
        let user = format!("import * as a from \"./a\";\n{code}\n");
        assert_silent(name, &moved(&user));
    }
}

#[test]
fn a_statement_that_is_no_error_is_silent() {
    for (name, user) in [
        ("ts-ignore on the import", format!("// @ts-ignore\n{READ}")),
        ("ts-nocheck, read", format!("// @ts-nocheck\n{READ}")),
        ("ts-nocheck, re-export", format!("// @ts-nocheck\n{REEXPORT}")),
        ("ts-ignore on the re-export", REEXPORT.replace("export {", "// @ts-ignore\nexport {")),
        ("read from the new place", READ.replace("./a", "./c")),
        ("re-export from the new place", REEXPORT.replace("./a", "./c")),
        ("re-export of another name", REEXPORT.replace("run", "other as run")),
        ("path alias, read", READ.replace("./a", "@/a")),
        ("path alias, re-export", REEXPORT.replace("./a", "@/a")),
    ] {
        assert_silent(name, &moved(&user));
    }
}

/// Without types a missing member is `undefined`, which code may expect.
#[test]
fn a_read_in_javascript_that_may_be_a_test_is_silent() {
    for (name, code) in [
        ("if", "if (a.run) a.run();"),
        ("optional call", "a.run?.();"),
        ("optional member", "a?.run();"),
        ("typeof", "export const y = typeof a.run;"),
        ("and", "export const y = a.run && a.run();"),
        ("try", "try {\n  a.run();\n} catch {}"),
        ("passed on", "export const y = [a.run];"),
    ] {
        let user = format!("import * as a from \"./a.js\";\n{code}\n");
        for (home, importer) in [("a.js", "b.js"), ("a.ts", "b.js"), ("a.js", "b.ts")] {
            assert_silent(name, &moved_js(home, importer, &user));
        }
    }
    // The same files with a read that can't be a test.
    let user = "import * as a from \"./a.js\";\na.run();\nnew a.run();\na.run.name;\n";
    for (home, importer) in [("a.js", "b.js"), ("a.ts", "b.js"), ("a.js", "b.ts")] {
        for (side, _, _) in SIDES {
            let found = findings(&moved_js(home, importer, user), side);
            assert_eq!(found.len(), 1, "{home}, {importer}, {side:?}: {found:?}");
        }
    }
}
