//! An import one side adds of a name whose declaration lost its `export` on the
//! other side: git merges it clean and it does not resolve (bead yonk-dxtzz).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, dropping, using, merged]`.
type File<'a> = [&'a str; 5];

const HOME: &str = "export function h() {\n  return 1;\n}\nexport const v = h();\n";
const HOME_LEFT: &str = "function h() {\n  return 1;\n}\nexport const v = h();\n";
const USE: &str = "import { h } from \"./a\";\n\nexport const w = h();\n";

/// A file only the dropping side changed.
const fn dropped<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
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

/// Every finding of the merge, `dropping` being the side given.
fn findings(files: &[File], dropping: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&[path, base, dropping_text, using, merged]| {
            let (ours, theirs) = match dropping {
                MergeSide::Ours => (dropping_text, using),
                MergeSide::Theirs => (using, dropping_text),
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

/// The merges with one finding, in `b.ts`, about `h` of `a.ts`.
fn positives() -> Vec<(&'static str, Vec<File<'static>>)> {
    let home = dropped("a.ts", HOME, HOME_LEFT);
    vec![
        ("function", vec![home, added("b.ts", "", USE)]),
        (
            "const",
            vec![
                dropped(
                    "a.ts",
                    "export const h = () => 1;\nexport const v = h();\n",
                    "const h = () => 1;\nexport const v = h();\n",
                ),
                added("b.ts", "", USE),
            ],
        ),
        (
            "class",
            vec![
                dropped(
                    "a.ts",
                    "export class h {}\nexport const v = new h();\n",
                    "class h {}\nexport const v = new h();\n",
                ),
                added(
                    "b.ts",
                    "",
                    "import { h } from \"./a\";\n\nexport const w = new h();\n",
                ),
            ],
        ),
        (
            "interface",
            vec![
                dropped(
                    "a.ts",
                    "export interface h {}\nexport type V = h[];\n",
                    "interface h {}\nexport type V = h[];\n",
                ),
                added(
                    "b.ts",
                    "",
                    "import type { h } from \"./a\";\n\nexport type W = h;\n",
                ),
            ],
        ),
        (
            "renamed import",
            vec![
                home,
                added(
                    "b.ts",
                    "",
                    "import { h as k } from \"./a\";\n\nexport const w = k();\n",
                ),
            ],
        ),
        (
            "with its extension",
            vec![
                home,
                added(
                    "b.ts",
                    "",
                    "import { h } from \"./a.js\";\n\nexport const w = h();\n",
                ),
            ],
        ),
        (
            "importer that was there",
            vec![
                home,
                added(
                    "b.ts",
                    "export const z = 1;\n",
                    "import { h } from \"./a\";\n\nexport const z = 1;\nexport const w = h();\n",
                ),
            ],
        ),
    ]
}

#[test]
fn reports_the_import_of_a_name_no_longer_exported() {
    for (name, files) in positives() {
        for (side, by, other) in SIDES {
            let want = Finding {
                path: Some("b.ts".to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "h".to_string(),
                side: Some(side),
                message: format!(
                    "{by} stopped exporting `h` from `a.ts`, but {other} added an import of it"
                ),
            };
            assert_eq!(findings(&files, side), [want], "{name}, {side:?}");
        }
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for (name, files) in positives() {
        let only_dropping: Vec<File> = files
            .iter()
            .map(|&[path, base, dropping, _, _]| [path, base, dropping, base, dropping])
            .collect();
        let only_using: Vec<File> = files
            .iter()
            .map(|&[path, base, _, using, _]| [path, base, base, using, using])
            .collect();
        assert_silent(&format!("{name}: dropping side only"), &only_dropping);
        assert_silent(&format!("{name}: using side only"), &only_using);
    }
}

/// `a.ts` goes from `before` to `after`, and the other side imports `h`.
fn silent_home(name: &str, before: &str, after: &str) {
    assert_silent(
        name,
        &[dropped("a.ts", before, after), added("b.ts", "", USE)],
    );
}

#[test]
fn an_export_list_is_silent() {
    let listed = format!("{HOME_LEFT}export {{ h }};\n");
    let renamed = format!("{HOME_LEFT}export {{ h as k }};\n");
    let default = format!("{HOME_LEFT}export default h;\n");
    silent_home("now in a list", HOME, &listed);
    silent_home("now under another name", HOME, &renamed);
    silent_home("now the default export", HOME, &default);
    silent_home("dropped from a list", &listed, HOME_LEFT);
}

#[test]
fn a_module_that_may_pass_the_name_on_is_silent() {
    let star = format!("{HOME_LEFT}export * from \"./c\";\n");
    assert_silent(
        "export star",
        &[
            dropped("a.ts", HOME, &star),
            same("c.ts", "export function h() {\n  return 2;\n}\n"),
            added("b.ts", "", USE),
        ],
    );
    silent_home(
        "export equals",
        HOME,
        "function h() {\n  return 1;\n}\nexport = { h };\n",
    );
    let common = format!("{HOME_LEFT}exports.h = h;\n");
    silent_home("CommonJS", HOME, &common);
}

#[test]
fn a_barrel_is_silent() {
    let c = same("c.ts", "export function h() {\n  return 1;\n}\n");
    assert_silent(
        "the home becomes a barrel",
        &[
            dropped(
                "a.ts",
                HOME,
                "import { h } from \"./c\";\nexport { h };\nexport const v = h();\n",
            ),
            c,
            added("b.ts", "", USE),
        ],
    );
    let through_index = USE.replace("./a", "./index");
    assert_silent(
        "the import names a barrel of another module",
        &[
            dropped("a.ts", HOME, HOME_LEFT),
            c,
            same("index.ts", "export { h } from \"./c\";\n"),
            added("b.ts", "", &through_index),
        ],
    );
}

#[test]
fn a_home_that_can_not_be_read_with_certainty_is_silent() {
    let broken = format!("{HOME_LEFT}export const = ;\n");
    silent_home("syntax error", HOME, &broken);
    let destructured = format!("{HOME_LEFT}export const {{ k }} = make();\n");
    silent_home("destructured export", HOME, &destructured);
    silent_home(
        "script",
        "export function h() {\n  return 1;\n}\n",
        "function h() {\n  return 1;\n}\n",
    );
    silent_home(
        "one overload still exported",
        "export function h(a: string): void;\nexport function h(a: any) {}\nexport const v = 1;\n",
        "export function h(a: string): void;\nfunction h(a: any) {}\nexport const v = 1;\n",
    );
    silent_home(
        "the type of that name still exported",
        "export type h = 1;\nexport const h = 1;\nexport const v = 1;\n",
        "export type h = 1;\nconst h = 1;\nexport const v = 1;\n",
    );
}

/// The name is gone from the top level: whatever is said, it is not that the
/// module stopped exporting it.
#[test]
fn a_method_of_that_name_is_not_the_declaration() {
    let files = [
        dropped(
            "a.ts",
            "export function h() {\n  return 1;\n}\nexport class K {\n  h() {}\n}\n",
            "export class K {\n  h() {}\n}\n",
        ),
        added("b.ts", "", USE),
    ];
    for (side, _, _) in SIDES {
        let found = findings(&files, side);
        assert!(
            found.iter().all(|f| !f.message.contains("stopped exporting")),
            "{found:?}"
        );
    }
}

#[test]
fn an_unclear_or_silenced_import_is_silent() {
    let home = dropped("a.ts", HOME, HOME_LEFT);
    for (name, importer) in [
        ("path alias", USE.replace("./a", "@/a")),
        ("ts-ignore", format!("// @ts-ignore\n{USE}")),
        (
            "namespace import",
            "import * as a from \"./a\";\n\nexport const w = a.v;\n".to_string(),
        ),
        ("another name", USE.replace('h', "v").replace("v()", "v")),
    ] {
        assert_silent(name, &[home, added("b.ts", "", &importer)]);
    }
    for (name, other) in [
        (
            "declaration file beside it",
            same("a.d.ts", "export declare function h(): number;\n"),
        ),
        (
            "a file that can't be read",
            same("x.vue", "import { h } from \"./a\";\n"),
        ),
    ] {
        assert_silent(name, &[home, other, added("b.ts", "", USE)]);
    }
}

#[test]
fn an_import_that_was_already_broken_is_silent() {
    let home = dropped("a.ts", HOME, HOME_LEFT);
    assert_silent(
        "both sides dropped the export",
        &[
            ["a.ts", HOME, HOME_LEFT, HOME_LEFT, HOME_LEFT],
            added("b.ts", "", USE),
        ],
    );
    let edited = format!("{USE}export const more = 1;\n");
    assert_silent(
        "the import is in base",
        &[home, added("b.ts", USE, &edited)],
    );
    assert_silent(
        "the dropping side still imports it elsewhere",
        &[home, same("d.ts", USE), added("b.ts", "", USE)],
    );
    let more = format!("{HOME_LEFT}export const more = 1;\n");
    silent_home("base never exported it", HOME_LEFT, &more);
}
