//! An import one side adds of an export that the other side turned from a named
//! one into the default one, or the reverse: git merges it clean and it does
//! not resolve (bead yonk-1lp83.114).
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, exporting, using, merged]`.
type File<'a> = [&'a str; 5];

const NAMED: &str = "export function run() {\n  return 1;\n}\n";
const DEFAULT: &str = "export default function run() {\n  return 1;\n}\n";
const U: &str = "export const u = 0;\n";
const USE_NAMED: &str = "import { run } from './a';\nexport const u = run();\n";
const USE_DEFAULT: &str = "import run from './a';\nexport const u = run();\n";

/// A file only the side that changes the export changed.
const fn exporting<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the side that adds the import changed.
const fn using<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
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

/// Every finding of the merge, `side` being the one that changes the export.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&[path, base, exporting, using, merged]| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (exporting, using),
                MergeSide::Theirs => (using, exporting),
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

/// `a.ts` goes from `before` to `after`, and the other side imports `run`.
fn silent_home(name: &str, before: &str, after: &str) {
    assert_silent(
        name,
        &[exporting("a.ts", before, after), using("u.ts", U, USE_NAMED)],
    );
}

/// Merges where the named export `run` of `a.ts` became the default one.
fn named_to_default() -> Vec<(&'static str, [File<'static>; 2])> {
    let home = exporting("a.ts", NAMED, DEFAULT);
    let importer = using("u.ts", U, USE_NAMED);
    vec![
        ("ts-const-enum-default-export", [home, importer]),
        (
            "async function",
            [
                exporting(
                    "a.ts",
                    "export async function run() {}\n",
                    "export default async function run() {}\n",
                ),
                importer,
            ],
        ),
        (
            "class",
            [
                exporting(
                    "a.ts",
                    "export class run {}\n",
                    "export default class run {}\n",
                ),
                using(
                    "u.ts",
                    U,
                    "import { run } from './a';\nexport const u = new run();\n",
                ),
            ],
        ),
        (
            "interface",
            [
                exporting(
                    "a.ts",
                    "export interface run {}\n",
                    "export default interface run {}\n",
                ),
                using(
                    "u.ts",
                    U,
                    "import type { run } from './a';\nexport const u: run = {};\n",
                ),
            ],
        ),
        (
            "renamed import",
            [
                home,
                using(
                    "u.ts",
                    U,
                    "import { run as r } from './a';\nexport const u = r();\n",
                ),
            ],
        ),
        (
            "with its extension",
            [
                home,
                using(
                    "u.ts",
                    U,
                    "import { run } from './a.js';\nexport const u = run();\n",
                ),
            ],
        ),
        (
            "beside a default interface",
            [
                exporting(
                    "a.ts",
                    "export default interface Options {}\nexport function run() {}\n",
                    "export default function run() {}\nexport default interface Options {}\n",
                ),
                importer,
            ],
        ),
        ("new importer", [home, using("u.ts", "", USE_NAMED)]),
    ]
}

/// The bead's example the other way round.
const DEFAULT_TO_NAMED: [File; 2] = [
    exporting("a.ts", DEFAULT, NAMED),
    using("u.ts", U, USE_DEFAULT),
];

fn assert_reported(name: &str, files: &[File], message: impl Fn(&str, &str) -> String) {
    for (side, by, other) in SIDES {
        let want = Finding {
            path: Some("u.ts".to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "run".to_string(),
            side: Some(side),
            message: message(by, other),
        };
        assert_eq!(findings(files, side), [want], "{name}, {side:?}");
    }
}

#[test]
fn reports_a_named_import_of_what_is_now_the_default_export() {
    for (name, files) in named_to_default() {
        assert_reported(name, &files, |by, other| {
            format!(
                "{by} made the named export `run` of `a.ts` its default export, but {other} \
                 added a named import of it from there"
            )
        });
    }
}

#[test]
fn reports_a_default_import_of_what_is_now_a_named_export() {
    assert_reported("default to named", &DEFAULT_TO_NAMED, |by, other| {
        format!(
            "{by} removed the default export of `a.ts`, which is now the named export `run`, \
             but {other} added a default import of it from there"
        )
    });
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    let mut cases = named_to_default();
    cases.push(("default to named", DEFAULT_TO_NAMED));
    for (name, files) in cases {
        let only_exporting =
            files.map(|[path, base, exporting, _, _]| [path, base, exporting, base, exporting]);
        let only_using = files.map(|[path, base, _, using, _]| [path, base, base, using, using]);
        assert_silent(&format!("{name}: exporting side only"), &only_exporting);
        assert_silent(&format!("{name}: using side only"), &only_using);
    }
}

#[test]
fn a_module_that_still_exports_the_name_is_silent() {
    silent_home("in a list", NAMED, &format!("{DEFAULT}export {{ run }};\n"));
    assert_silent(
        "still the default too",
        &[
            exporting(
                "a.ts",
                DEFAULT,
                &format!("{NAMED}export {{ run as default }};\n"),
            ),
            using("u.ts", U, USE_DEFAULT),
        ],
    );
}

#[test]
fn a_module_that_may_pass_the_name_on_is_silent() {
    let star = format!("{DEFAULT}export * from './c';\n");
    assert_silent(
        "export star",
        &[
            exporting("a.ts", NAMED, &star),
            same("c.ts", "export function run() {\n  return 2;\n}\n"),
            using("u.ts", U, USE_NAMED),
        ],
    );
    silent_home(
        "export star of a file outside the merge",
        NAMED,
        &star.replace("./c", "./elsewhere"),
    );
    silent_home(
        "CommonJS",
        NAMED,
        &format!("{DEFAULT}exports.run = run;\n"),
    );
    silent_home(
        "export equals",
        NAMED,
        "function run() {\n  return 1;\n}\nexport = run;\n",
    );
    silent_home(
        "export equals beside the default",
        NAMED,
        &format!("{DEFAULT}export = {{ run }};\n"),
    );
}

#[test]
fn a_path_that_may_name_another_file_is_silent() {
    let home = exporting("a.ts", NAMED, DEFAULT);
    let importer = using("u.ts", U, USE_NAMED);
    assert_silent(
        "a directory of that name",
        &[home, same("a/index.ts", NAMED), importer],
    );
    assert_silent(
        "a declaration file beside it",
        &[
            home,
            same("a.d.ts", "export declare function run(): number;\n"),
            importer,
        ],
    );
    let alias = USE_NAMED.replace("./a", "@/a");
    assert_silent("a path alias", &[home, using("u.ts", U, &alias)]);
}

/// Known misses: the declaration itself does not say `default`.
#[test]
fn a_separate_default_export_is_silent() {
    let local = NAMED.replace("export ", "");
    silent_home(
        "export default run",
        NAMED,
        &format!("{local}export default run;\n"),
    );
    silent_home(
        "run as default",
        NAMED,
        &format!("{local}export {{ run as default }};\n"),
    );
}

#[test]
fn an_import_that_was_already_broken_is_silent() {
    let edited = format!("{USE_NAMED}export const more = 1;\n");
    assert_silent(
        "the import is in base",
        &[
            exporting("a.ts", NAMED, DEFAULT),
            using("u.ts", USE_NAMED, &edited),
        ],
    );
    assert_silent(
        "both sides made it the default",
        &[
            ["a.ts", NAMED, DEFAULT, DEFAULT, DEFAULT],
            using("u.ts", U, USE_NAMED),
        ],
    );
    let more = format!("{DEFAULT}export const more = 1;\n");
    silent_home("already the default in base", DEFAULT, &more);
}

#[test]
fn an_import_with_its_type_errors_off_is_silent() {
    let ignored = format!("// @ts-ignore\n{USE_NAMED}");
    assert_silent(
        "ts-ignore",
        &[
            exporting("a.ts", NAMED, DEFAULT),
            using("u.ts", U, &ignored),
        ],
    );
}
