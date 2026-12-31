//! An import one side adds of a file the other side deleted: git merges it
//! clean and the path no longer resolves (bead yonk-1lp83.47).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, deleting, using, merged]`.
type File<'a> = [&'a str; 5];

const UTIL: &str = "export default function x() {\n  return 1;\n}\n";
const USE: &str = "import y from './util';\n\nexport const used = y();\n";

/// A file only the deleting side changed.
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

fn versions<'a>(files: &[File<'a>], deleting: MergeSide) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&[path, base, deleting_text, using, merged]| {
            let (ours, theirs) = match deleting {
                MergeSide::Ours => (deleting_text, using),
                MergeSide::Theirs => (using, deleting_text),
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

/// Every finding but the review warnings, and how often the repository, which
/// also has the files in `repo`, was read.
fn check(files: &[File], repo: &[(&str, &str)], deleting: MergeSide) -> (Vec<Finding>, usize) {
    let repo = Repo {
        files: repo,
        reads: Cell::new(0),
    };
    let mut found = check_merge_in(&versions(files, deleting), &repo);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    (found, repo.reads.get())
}

fn assert_silent_in(name: &str, files: &[File], repo: &[(&str, &str)]) {
    for (side, _, _) in SIDES {
        assert_eq!(check(files, repo, side).0, [], "{name}, {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    assert_silent_in(name, files, &[]);
}

/// The merge that deletes `src/util.ts` and adds `importer` as `src/a.ts`.
fn util_deleted(importer: &str) -> [File<'_>; 2] {
    [
        removed("src/util.ts", UTIL, ""),
        added("src/a.ts", "", importer),
    ]
}

/// The merges with one finding: a name, the deleted file and its text, the
/// importer and its text, and the path in the import.
const POSITIVES: [(&str, &str, &str, &str, &str, &str); 23] = [
    ("case 1: default import", "src/util.ts", UTIL, "src/a.ts", USE, "./util"),
    (
        "case 2: side effects only",
        "src/setup.ts",
        "globalThis.ready = true;\n",
        "src/a.ts",
        "import './setup';\n",
        "./setup",
    ),
    (
        "case 3: JSON",
        "src/data.json",
        "{ \"a\": 1 }\n",
        "src/a.ts",
        "import d from './data.json';\n\nexport const used = d;\n",
        "./data.json",
    ),
    ("export star", "src/util.ts", UTIL, "src/a.ts", "export * from './util';\n", "./util"),
    (
        "an import type as a type argument",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "export const used = load<typeof import('./util')>();\n",
        "./util",
    ),
    (
        "export from",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "export { default as a } from './util';\n",
        "./util",
    ),
    (
        "require",
        "src/util.js",
        "module.exports = () => 1;\n",
        "src/a.js",
        "const y = require('./util');\n\ny();\n",
        "./util",
    ),
    (
        "import equals",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "import y = require('./util');\n\ny();\n",
        "./util",
    ),
    (
        "dynamic import",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "export const load = () => import('./util').then((m) => m.default);\n",
        "./util",
    ),
    (
        "namespace import",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "import * as u from './util';\n\nexport const used = u;\n",
        "./util",
    ),
    (
        "js naming ts",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "import y from './util.js';\n\nexport const used = y();\n",
        "./util.js",
    ),
    (
        "mjs naming mts",
        "src/util.mts",
        UTIL,
        "src/a.mts",
        "import y from './util.mjs';\n\nexport const used = y();\n",
        "./util.mjs",
    ),
    ("a directory's index", "src/util/index.ts", UTIL, "src/a.ts", USE, "./util"),
    (
        "the own directory",
        "src/index.ts",
        UTIL,
        "src/a.ts",
        "import y from '.';\n\nexport const used = y();\n",
        ".",
    ),
    (
        "a directory above",
        "src/util.ts",
        UTIL,
        "src/deep/er/a.ts",
        "import y from '../../util';\n\nexport const used = y();\n",
        "../../util",
    ),
    ("at the root", "util.ts", UTIL, "a.ts", USE, "./util"),
    ("its new test", "src/util.ts", UTIL, "src/util.test.ts", USE, "./util"),
    (
        "a stylesheet",
        "src/a.css",
        "a {}\n",
        "src/a.tsx",
        "import './a.css';\n",
        "./a.css",
    ),
    (
        "a dotted name",
        "src/a.model.ts",
        UTIL,
        "src/a.ts",
        "import y from './a.model';\n\nexport const used = y();\n",
        "./a.model",
    ),
    (
        "twice in one file",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "import y from './util';\nexport * from './util';\n\nexport const used = y();\n",
        "./util",
    ),
    (
        "another import is ignored",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "// @ts-ignore\nimport z from './gone';\n\nimport y from './util';\n\nexport const used = y(z);\n",
        "./util",
    ),
    (
        "a try elsewhere",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "import y from './util';\n\ntry {\n  y();\n} catch {}\n",
        "./util",
    ),
    (
        "a catch on something else",
        "src/util.ts",
        UTIL,
        "src/a.ts",
        "run(() => import('./util')).then((m) => m);\n",
        "./util",
    ),
];

#[test]
fn reports_the_import_of_a_deleted_file() {
    for (name, home, text, importer, import, source) in POSITIVES {
        let files = [removed(home, text, ""), added(importer, "", import)];
        for (side, by, other) in SIDES {
            let want = Finding {
                path: Some(importer.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: source.to_string(),
                side: Some(side),
                message: format!(
                    "{by} deleted `{home}`, but {other} added an import of it (`{source}`) that \
                     the merge kept"
                ),
            };
            let (found, reads) = check(&files, &[], side);
            assert_eq!(found, [want], "{name}, {side:?}");
            assert_eq!(reads, 1, "{name}, {side:?}");
        }
    }
}

#[test]
fn reports_an_import_added_to_an_existing_file() {
    let before = "export const used = 1;\n";
    let files = [
        removed("src/util.ts", UTIL, ""),
        added("src/a.ts", before, USE),
    ];
    for (side, _, _) in SIDES {
        assert_eq!(check(&files, &[], side).0.len(), 1, "{side:?}");
    }
}

/// Each side deletes a file the other one starts to import, and both are
/// looked up at once.
#[test]
fn reports_both_directions_with_one_read() {
    let files = [
        removed("src/util.ts", UTIL, ""),
        added("src/a.ts", "", USE),
        added("src/setup.ts", "globalThis.ready = true;\n", ""),
        removed("src/b.ts", "", "import './setup';\n"),
    ];
    for (side, _, _) in SIDES {
        let (found, reads) = check(&files, &[], side);
        let paths: Vec<_> = found.iter().filter_map(|f| f.path.as_deref()).collect();
        assert_eq!(paths, ["src/a.ts", "src/b.ts"], "{side:?}");
        assert_eq!(reads, 1, "{side:?}");
    }
}

/// `util.ts` and `util/index.ts` both go: the import named only one.
#[test]
fn one_import_gives_one_finding() {
    let files = [
        removed("src/util/index.ts", UTIL, ""),
        removed("src/util.ts", UTIL, ""),
        added("src/a.ts", "", USE),
    ];
    for (side, _, _) in SIDES {
        let (found, _) = check(&files, &[], side);
        assert_eq!(found.len(), 1, "{side:?}: {found:?}");
        assert!(found[0].message.contains("`src/util.ts`"), "{found:?}");
    }
}

/// Only one side changed anything, so the merge is that side.
#[test]
fn a_one_sided_merge_is_silent() {
    for (name, home, text, importer, import, _) in POSITIVES {
        assert_silent(&format!("{name}: deleted only"), &[removed(home, text, "")]);
        assert_silent(
            &format!("{name}: added only"),
            &[same(home, text), added(importer, "", import)],
        );
        assert_silent(
            &format!("{name}: both on one side"),
            &[removed(home, text, ""), removed(importer, "", import)],
        );
    }
}

#[test]
fn a_path_to_another_file_is_silent() {
    for (path, text) in [
        ("src/util/index.ts", UTIL),
        ("src/util/index.js", UTIL),
        ("src/util/package.json", "{ \"main\": \"x.js\" }\n"),
        ("src/util.js", UTIL),
        ("src/util.tsx", UTIL),
        ("src/util.d.ts", "export default function x(): number;\n"),
        ("src/util.json", "{}\n"),
        ("src/util.svg", "<svg/>\n"),
        ("src/util.vue", "<template/>\n"),
        ("src/util.ios.ts", UTIL),
    ] {
        let [util, importer] = util_deleted(USE);
        assert_silent(path, &[util, removed(path, "", text), importer]);
        assert_silent(path, &[util, importer, added(path, "", text)]);
        assert_silent_in(path, &[util, importer], &[(path, text)]);
    }
    let [util, importer] = util_deleted(USE);
    let empty = same("src/util/index.ts", "");
    assert_silent("an added empty file", &[util, empty, importer]);
    // A side effect only: `moved_import_ecma` reports a default import here.
    let renamed = removed("src/Util.ts", "", UTIL);
    let effect = added("src/a.ts", "", "import './util';\n");
    assert_silent("only the case changed", &[util, renamed, effect]);
    let deleted_too = removed("src/util.js", UTIL, "");
    for (side, _, _) in SIDES {
        let (found, _) = check(&[util, deleted_too, importer], &[], side);
        assert_eq!(found.len(), 1, "the other file is gone too: {found:?}");
        let (found, _) = check(&[util, importer], &[("src/util.test.ts", USE)], side);
        assert_eq!(found.len(), 1, "a test is no replacement: {found:?}");
    }
}

#[test]
fn a_path_that_is_not_plainly_relative_is_silent() {
    for source in ["'util'", "'@/util'", "'src/util'", "'~/util'", "'./other'", "'../../util'"] {
        let import = USE.replace("'./util'", source);
        assert_silent(source, &util_deleted(&import));
    }
    for importer in [
        "export const y = import(`./util`);\n",
        "const name = 'x';\nexport const y = import(`./${name}`);\n",
        "const path = './util';\nexport const y = require(path);\n",
        "export const y = require('./' + 'util');\n",
        "export const y = load('./util');\n",
        "// import y from './util';\nexport const y = 1;\n",
        "import y from './\\u0075til';\n\nexport const used = y();\n",
    ] {
        assert_silent(importer, &util_deleted(importer));
    }
}

/// `./util.ts` never named `util.js`, and nothing adds `.mts`.
#[test]
fn another_extension_is_silent() {
    for (home, source) in [
        ("src/util.js", "./util.ts"),
        ("src/util.ts", "./util.mjs"),
        ("src/util.ts", "./util.jsx"),
        ("src/util.mts", "./util"),
    ] {
        let import = USE.replace("./util", source);
        let files = [removed(home, UTIL, ""), added("src/a.ts", "", &import)];
        assert_silent(&format!("{source} for {home}"), &files);
    }
}

#[test]
fn an_import_that_is_not_new_is_silent() {
    let util = removed("src/util.ts", UTIL, "");
    let edited = format!("{USE}export const more = 1;\n");
    let respelled = USE.replace("./util", "./util.js");
    for (name, files) in [
        ("already in base", vec![util, added("src/a.ts", USE, &edited)]),
        ("respelled", vec![util, added("src/a.ts", USE, &respelled)]),
        (
            "both sides added it",
            vec![util, ["src/a.ts", "", USE, USE, USE]],
        ),
        (
            "both sides deleted it",
            vec![["src/util.ts", UTIL, "", "", ""], added("src/a.ts", "", USE)],
        ),
        ("missing before", vec![added("src/a.ts", "", USE)]),
        (
            "added and dropped again",
            vec![["src/util.ts", "", "", UTIL, ""], added("src/a.ts", "", USE)],
        ),
        (
            "the deleting side imports it elsewhere",
            vec![util, same("src/b.ts", USE), added("src/a.ts", "", USE)],
        ),
        (
            "the deleting side imports it in a file that is not read",
            vec![
                util,
                same("src/b.vue", "<script>\nimport y from './util';\n</script>\n"),
                added("src/a.ts", "", USE),
            ],
        ),
        (
            "the importer was renamed",
            vec![
                util,
                added("src/old.ts", USE, ""),
                added("src/a.ts", "", USE),
            ],
        ),
        (
            "the merge dropped the import",
            vec![util, ["src/a.ts", "", "", USE, "export const used = 1;\n"]],
        ),
    ] {
        assert_silent(name, &files);
    }
}

#[test]
fn an_import_that_copes_with_a_missing_file_is_silent() {
    for importer in [
        "let y;\ntry {\n  y = require('./util');\n} catch {}\n",
        "try {\n  await import('./util');\n} catch {}\n",
        "import('./util').catch(() => null);\n",
        "import('./util').then((m) => m.default).catch(() => null);\n",
        "import('./util').then((m) => m.default, () => null);\n",
        "// @ts-ignore\nimport y from './util';\n",
        "// @ts-expect-error built later\nexport * from './util';\n",
        "// @ts-ignore\nexport const y = import('./util');\n",
        "// @ts-nocheck\nimport y from './util';\n",
        "define(function (require) {\n  const y = require('./util');\n});\n",
        "const require = (path) => path;\nconst y = require('./util');\n",
        "const { require } = window;\nconst y = require('./util');\n",
        "const y = require('./util', 1);\n",
    ] {
        assert_silent(importer, &util_deleted(importer));
    }
}

#[test]
fn anything_uncertain_is_silent() {
    let [util, importer] = util_deleted(USE);
    let ignored = removed(".gitignore", "dist\n", "dist\nsrc/util.ts\n");
    assert_silent("generated now", &[ignored, util, importer]);
    for (name, path) in [("a space", "my src/"), ("a tab", "my\tsrc/")] {
        let (home, user) = (format!("{path}util.ts"), format!("{path}a.ts"));
        assert_silent(name, &[removed(&home, UTIL, ""), added(&user, "", USE)]);
    }
    let broken = format!("{USE}const = ;\n");
    assert_silent("a syntax error", &util_deleted(&broken));
    let above = USE.replace("./util", "../../../util");
    assert_silent("above the root", &util_deleted(&above));
    let types = removed("src/util.d.ts", UTIL, "");
    assert_silent("a declaration file", &[types, importer]);
    // The repository is ours, which still has the file, but empty.
    let files = versions(&[util, importer], MergeSide::Ours);
    let repo = Repo {
        files: &[("src/util.ts", "\n")],
        reads: Cell::new(0),
    };
    assert_eq!(check_merge_in(&files, &repo), [], "emptied");
    assert_eq!(check_merge(&files), [], "no repository");
}

#[test]
fn a_gitignore_that_ignores_nothing_more_does_not_matter() {
    let [util, importer] = util_deleted(USE);
    let ignore = removed(".gitignore", "dist\nout\n", "# Built\n\ndist\n");
    for (side, _, _) in SIDES {
        let (found, _) = check(&[ignore, util, importer], &[], side);
        assert_eq!(found.len(), 1, "{side:?}: {found:?}");
    }
}

/// The name that is gone is reported already.
#[test]
fn a_named_import_is_reported_once() {
    let home = "export function x() {\n  return 1;\n}\nexport default x;\n";
    for importer in [
        "import { x } from './util';\n\nexport const used = x();\n",
        "import y, { x } from './util';\n\nexport const used = y(x());\n",
    ] {
        let files = [
            removed("src/util.ts", home, ""),
            added("src/a.ts", "", importer),
        ];
        for (side, _, _) in SIDES {
            let (found, _) = check(&files, &[], side);
            assert_eq!(found.len(), 1, "{importer}, {side:?}: {found:?}");
        }
    }
}

#[test]
fn nothing_is_read_without_a_deleted_file_and_a_new_import() {
    let edited = removed("src/util.ts", UTIL, "export default 1;\n");
    let [util, importer] = util_deleted(USE);
    let other = added("src/a.ts", "", "export const util = 1;\n");
    for (name, files) in [
        ("nothing deleted", [edited, importer]),
        ("no import of it", [util, other]),
    ] {
        for (side, _, _) in SIDES {
            assert_eq!(check(&files, &[], side), (vec![], 0), "{name}, {side:?}");
        }
    }
}
