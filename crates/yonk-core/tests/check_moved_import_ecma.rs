//! An import one side adds of a name the other side moved out of that module,
//! or whose default export it made a named one: git merges it clean and it no
//! longer resolves (bead yonk-1lp83.24.1).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, removing, using, merged]`.
type File<'a> = [&'a str; 5];

const USE: &str = "import { X } from './b';\n\nexport const used = X;\n";
const USE_DEFAULT: &str = "import N from './b';\n\nexport const used = N;\n";
const HOME: &str = "export const X = 1;\nexport const keep = 2;\n";
const HOME_LEFT: &str = "export const keep = 2;\n";
const NEW_HOME: &str = "export const X = 1;\n";
const DEFAULT_HOME: &str = "const N = 1;\n\nexport default N;\n";
const NAMED_HOME: &str = "export const N = 1;\n";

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

fn versions<'a>(files: &[File<'a>], removing: MergeSide) -> Vec<FileVersions<'a>> {
    files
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
        .collect()
}

/// The broken references of the merge, `removing` being the side given.
fn broken(files: &[File], removing: MergeSide) -> Vec<Finding> {
    let mut found = check_merge(&versions(files, removing));
    found.retain(|f| f.kind == FindingKind::BrokenReference);
    found
}

/// The merge's tree beyond its own files, counting the reads.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: Cell<usize>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Every finding with the unchanged files `repo`, and how often they were read.
fn check_in(files: &[File], repo: &[(&str, &str)], removing: MergeSide) -> (Vec<Finding>, usize) {
    let repo = Repo {
        files: repo,
        reads: Cell::new(0),
    };
    let found = check_merge_in(&versions(files, removing), &repo);
    (found, repo.reads.get())
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(broken(files, side), [], "{name}, {side:?}");
    }
}

/// The merges with one finding, in `src/a.ts`: a name, the files, the symbol,
/// the home, and whether its default export is now a named one.
fn positives() -> Vec<(&'static str, Vec<File<'static>>, &'static str, &'static str, bool)> {
    let moved = |importer: &'static str| {
        vec![
            removed("src/b.ts", HOME, HOME_LEFT),
            removed("src/c.ts", "", NEW_HOME),
            added("src/a.ts", "", importer),
        ]
    };
    let b = "src/b.ts";
    vec![
        (
            "sentry FormContext: default made named",
            vec![
                removed(
                    "src/formContext.tsx",
                    "import {createContext} from 'react';\n\nconst FormContext = createContext({});\n\nexport default FormContext;\n",
                    "import {createContext} from 'react';\n\nexport const FormContext = createContext({});\n",
                ),
                added(
                    "src/a.ts",
                    "export const z = 1;\n",
                    "import FormContext from './formContext';\n\nexport const z = FormContext;\n",
                ),
            ],
            "FormContext",
            "src/formContext.tsx",
            true,
        ),
        (
            "default function made named, imported under another name",
            vec![
                removed(b, "export default function N() {}\n", "export function N() {}\n"),
                added("src/a.ts", "", "import { default as M } from './b';\n\nexport const used = M;\n"),
            ],
            "N",
            b,
            true,
        ),
        (
            "default class by export clause",
            vec![
                removed(b, "class N {}\nexport { N as default };\n", "class N {}\nexport { N };\n"),
                added("src/a.ts", "", USE_DEFAULT),
            ],
            "N",
            b,
            true,
        ),
        ("named moved", moved(USE), "X", b, false),
        (
            "renamed import",
            moved("import { X as Y } from './b';\n\nexport const used = Y;\n"),
            "X",
            b,
            false,
        ),
        (
            "with its extension",
            moved("import { X } from './b.js';\n\nexport const used = X;\n"),
            "X",
            b,
            false,
        ),
        (
            "type import",
            vec![
                removed(b, "export interface X {}\nexport type K = 1;\n", "export type K = 1;\n"),
                removed("src/c.ts", "", "export interface X {}\n"),
                added("src/a.ts", "", "import type { X } from './b';\n\nexport type U = X;\n"),
            ],
            "X",
            b,
            false,
        ),
        (
            "ambient declarations",
            vec![
                removed(b, "export declare const X: 1;\nexport const k = 1;\n", "export const k = 1;\n"),
                removed("src/c.ts", "", "export declare const X: 1;\n"),
                added("src/a.ts", "", USE),
            ],
            "X",
            b,
            false,
        ),
        (
            "moved to a file that was there",
            vec![
                removed(b, HOME, HOME_LEFT),
                removed("src/c.ts", "export const c = 1;\n", "export const c = 1;\nexport const X = 1;\n"),
                added("src/a.ts", "export const z = 1;\n", USE),
            ],
            "X",
            b,
            false,
        ),
        (
            "whole module moved",
            vec![
                removed(b, HOME, ""),
                removed("lib/b.ts", "", HOME),
                added("src/a.ts", "", USE),
            ],
            "X",
            b,
            false,
        ),
        (
            "whole module with a default moved",
            vec![
                removed(b, DEFAULT_HOME, ""),
                removed("lib/b.ts", "", DEFAULT_HOME),
                added("src/a.ts", "", USE_DEFAULT),
            ],
            "N",
            b,
            false,
        ),
        (
            "default moved and made named",
            vec![
                removed(b, DEFAULT_HOME, ""),
                removed("lib/n.ts", "", NAMED_HOME),
                added("src/a.ts", "", USE_DEFAULT),
            ],
            "N",
            b,
            false,
        ),
        (
            "index file",
            vec![
                removed("src/b/index.ts", HOME, HOME_LEFT),
                removed("src/c.ts", "", NEW_HOME),
                added("src/a.ts", "", USE),
            ],
            "X",
            "src/b/index.ts",
            false,
        ),
    ]
}

#[test]
fn reports_the_import_from_the_old_place() {
    for (name, files, symbol, home, made_named) in positives() {
        for (side, by, other) in SIDES {
            let message = if made_named {
                format!(
                    "{by} removed the default export of `{home}`, which is now the named export \
                     `{symbol}`, but {other} added a default import of it from there"
                )
            } else {
                format!(
                    "{by} moved `{symbol}` out of `{home}`, but {other} added an import of it \
                     from there"
                )
            };
            let want = Finding {
                path: Some("src/a.ts".to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(side),
                message,
            };
            assert_eq!(broken(&files, side), [want], "{name}, {side:?}");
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

/// `X` leaves `src/b.ts` for `src/c.ts`, but `src/b.ts` becomes `after`.
fn moved_leaving(name: &str, after: &str) {
    assert_silent(
        name,
        &[
            removed("src/b.ts", HOME, after),
            removed("src/c.ts", "", NEW_HOME),
            added("src/a.ts", "", USE),
        ],
    );
}

#[test]
fn a_module_that_passes_the_name_on_is_silent() {
    for (name, after) in [
        ("export from", "export { X } from './c';\n"),
        ("renamed export from", "export { Y as X } from './c';\n"),
        ("export star", "export * from './c';\n"),
        ("export star as", "export * as X from './c';\n"),
        ("import and export", "import { X } from './c';\n\nexport { X };\n"),
    ] {
        moved_leaving(name, after);
    }
    for (name, after) in [
        ("as default", "export const N = 1;\nexport { N as default };\n"),
        ("default from", "export { default } from './c';\nexport const N = 1;\n"),
        ("named as default from", "export { N as default, N } from './c';\n"),
    ] {
        assert_silent(
            name,
            &[
                removed("src/b.ts", DEFAULT_HOME, after),
                removed("src/c.ts", "", "export const N = 1;\nexport default N;\n"),
                added("src/a.ts", "", USE_DEFAULT),
            ],
        );
    }
}

#[test]
fn a_module_that_can_not_be_read_is_silent() {
    for (name, after) in [
        ("destructured", "export const { X } = make();\n"),
        ("export equals", "const all = { X: 1 };\nexport = all;\n"),
        ("CommonJS", "export const keep = 2;\nmodule.exports.X = 1;\n"),
        ("script", "const keep = 2;\n"),
        ("syntax error", "export const keep = 2;\nexport const = ;\n"),
        ("escaped name", "export const keep = 2;\nexport { keep as \\u0058 };\n"),
    ] {
        moved_leaving(name, after);
    }
    assert_silent(
        "wrapped default",
        &[
            removed("src/b.ts", "const N = 1;\nexport default memo(N);\n", NAMED_HOME),
            added("src/a.ts", "", USE_DEFAULT),
        ],
    );
    let moved = [
        removed("src/b.ts", HOME, HOME_LEFT),
        removed("src/c.ts", "", NEW_HOME),
        added("src/a.ts", "", USE),
    ];
    for (name, other) in [
        ("other language", same("src/x.vue", "import { X } from './b';\n")),
        ("broken file", same("src/x.ts", "import { X } from './b'; const = ;\n")),
        (
            "module declaration",
            same("src/x.ts", "declare module './b' {\n  export const X: 1;\n}\n"),
        ),
    ] {
        assert_silent(name, &[&moved[..], &[other]].concat());
    }
}

#[test]
fn a_path_to_not_exactly_one_file_is_silent() {
    for (name, home) in [
        ("became a directory", "src/b/index.ts"),
        ("became tsx", "src/b.tsx"),
        ("became a declaration file", "src/b.d.ts"),
        ("became a platform file", "src/b.ios.ts"),
    ] {
        assert_silent(
            name,
            &[
                removed("src/b.ts", HOME, ""),
                removed(home, "", HOME),
                added("src/a.ts", "", USE),
            ],
        );
    }
    for source in ["./other", "b", "@/b", "src/b", "../../../b"] {
        let importer = USE.replace("./b", source);
        assert_silent(
            source,
            &[
                removed("src/b.ts", HOME, HOME_LEFT),
                removed("src/c.ts", "", NEW_HOME),
                added("src/a.ts", "", &importer),
            ],
        );
    }
}

#[test]
fn an_import_that_was_already_broken_is_silent() {
    let new_home = removed("src/c.ts", "", NEW_HOME);
    let home = removed("src/b.ts", HOME, HOME_LEFT);
    assert_silent(
        "the using side lacks the name too",
        &[
            ["src/b.ts", HOME, HOME_LEFT, HOME_LEFT, HOME_LEFT],
            new_home,
            added("src/a.ts", "", USE),
        ],
    );
    assert_silent(
        "the name was never there",
        &[
            removed("src/b.ts", "export const j = 1;\n", HOME_LEFT),
            new_home,
            added("src/a.ts", "", USE),
        ],
    );
    let edited = format!("{USE}export const more = 1;\n");
    assert_silent(
        "the import is in base",
        &[home, new_home, added("src/a.ts", USE, &edited)],
    );
    assert_silent(
        "the removing side still imports it elsewhere",
        &[
            home,
            new_home,
            same("src/d.ts", USE),
            added("src/a.ts", "", USE),
        ],
    );
}

#[test]
fn an_import_that_is_no_error_is_silent() {
    for (name, importer) in [
        ("ts-ignore", format!("// @ts-ignore\n{USE}")),
        ("ts-expect-error", format!("// @ts-expect-error moved\n{USE}")),
        ("ts-nocheck", format!("// @ts-nocheck\n{USE}")),
        ("from the new place", USE.replace("./b", "./c")),
        ("another name", USE.replace('X', "keep")),
        ("namespace", "import * as b from './b';\n\nexport const used = b;\n".to_string()),
    ] {
        assert_silent(
            name,
            &[
                removed("src/b.ts", HOME, HOME_LEFT),
                removed("src/c.ts", "", NEW_HOME),
                added("src/a.ts", "", &importer),
            ],
        );
    }
}

/// `broken_references` already reports a name that is gone everywhere.
#[test]
fn a_deleted_name_is_reported_once() {
    let files = [
        removed("src/b.ts", HOME, HOME_LEFT),
        added("src/a.ts", "", USE),
    ];
    for (side, _, _) in SIDES {
        let found = broken(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("renamed or deleted"), "{found:?}");
    }
}

const INDEX: &str = "export function f() { return 2; }\nexport const z = 1;\n";
const INDEX_LEFT: &str = "export const z = 1;\n";
const OLD_C: &str = "export const q = 1;\n";
const NEW_C: &str = "export const q = 1;\nexport function f() { return 2; }\n";
const FILE_B: &str = "export function f() { return 1; }\n";

const ENDINGS: [&str; 7] = ["ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs"];

/// `f` moves from the index file `home` to `src/c.ts`; `src/u.ts` gets `user`.
fn index_moved<'a>(home: &'a str, user: &'a str) -> [File<'a>; 3] {
    [
        removed(home, INDEX, INDEX_LEFT),
        removed("src/c.ts", OLD_C, NEW_C),
        added("src/u.ts", "export const u = 0;\n", user),
    ]
}

fn user_of(source: &str) -> String {
    format!("import {{ f }} from '{source}';\nexport const u = f();\n")
}

/// `./b` is `b.ts` before `b/index.ts` (bead yonk-1lp83.65).
#[test]
fn an_unchanged_file_wins_over_the_index() {
    let user = user_of("./b");
    let files = index_moved("src/b/index.ts", &user);
    for (side, _, _) in SIDES {
        for ending in ENDINGS {
            let path = format!("src/b.{ending}");
            let got = check_in(&files, &[(&path, FILE_B)], side);
            assert_eq!(got, (vec![], 1), "{path}, {side:?}");
        }
        let (found, reads) = check_in(&files, &[], side);
        assert_eq!((found.len(), reads), (1, 1), "{side:?}: {found:?}");
        assert_eq!(found[0].kind, FindingKind::BrokenReference);
        assert_eq!(check_merge(&versions(&files, side)), found, "{side:?}");
        // Files that `./b` does not name.
        let others = [("src/b.json", "{}"), ("b.ts", FILE_B), ("src/b/b.ts", FILE_B)];
        assert_eq!(check_in(&files, &others, side), (found, 1), "{side:?}");
    }

    let user = user_of("./b.js");
    let files = index_moved("src/b.js/index.ts", &user);
    for (side, _, _) in SIDES {
        let got = check_in(&files, &[("src/b.ts", FILE_B)], side);
        assert_eq!(got, (vec![], 1), "directory with an extension, {side:?}");
        assert_eq!(check_in(&files, &[], side).0.len(), 1, "{side:?}");
    }
}

/// The repository never reads a path with a space, so nothing is known.
#[test]
fn a_path_that_cannot_be_read_is_silent() {
    let user = user_of("./b c");
    let files = index_moved("src/b c/index.ts", &user);
    for (side, _, _) in SIDES {
        assert_eq!(check_in(&files, &[], side), (vec![], 0), "{side:?}");
        assert_eq!(broken(&files, side).len(), 1, "{side:?}");
    }
}

#[test]
fn an_import_that_only_names_the_index_reads_nothing() {
    let unchanged = [("src/b.ts", FILE_B)];
    for (home, source, want) in [
        ("src/b/index.ts", "./b/index", 1),
        ("src/b/index.ts", "./b/", 1),
        ("src/b.ts", "./b", 1),
        ("src/b/index.ts", "./other", 0),
    ] {
        let user = user_of(source);
        for (side, _, _) in SIDES {
            let (found, reads) = check_in(&index_moved(home, &user), &unchanged, side);
            assert_eq!((found.len(), reads), (want, 0), "{source}, {side:?}");
        }
    }
}

/// Dropping the finding of `./b` must not drop the one of `./b/index`.
#[test]
fn a_shadowed_import_does_not_hide_a_broken_one() {
    let user = "import { f } from './b';\nimport { f as g } from './b/index';\nexport const u = f() + g();\n";
    let files = index_moved("src/b/index.ts", user);
    for (side, _, _) in SIDES {
        for unchanged in [&[("src/b.ts", FILE_B)][..], &[]] {
            let (found, reads) = check_in(&files, unchanged, side);
            assert_eq!((found.len(), reads), (1, 1), "{side:?}: {found:?}");
        }
    }
}
