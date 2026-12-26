//! Two `export *` lines in an index file that export the same name after each
//! side added one: git merges it clean and the name is ambiguous (bead
//! yonk-1lp83.335).
use yonk_core::checks::{
    check_merge, check_merge_in, is_in_dir, FileVersions, Finding, FindingKind, RepoFiles,
};

/// A file as `[path, base, one side, the other side, merged]`.
type File<'a> = [&'a str; 5];

const A: &str = "export const a = 1;\n";
const A_RUN: &str = "export const a = 1;\n\nexport function run() {\n  return 1;\n}\n";
const B: &str = "export const b = 1;\n";
const B_RUN: &str = "export const b = 1;\n\nexport function run() {\n  return 2;\n}\n";
const INDEX: &str = "export * from './a';\nexport * from './b';\n";
const INDEX_C: &str = "export * from './a';\nexport * from './b';\nexport * from './c';\n";
const USE: &str = "import { run } from './index';\n\nrun();\n";
const NONE: &str = "export {};\n";

/// A file only the one side changed.
const fn one<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the other side changed.
const fn other<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

const A_TS: File = one("a.ts", A, A_RUN);
const B_TS: File = other("b.ts", B, B_RUN);
const A_JS: File = one("a.js", A, A_RUN);
const B_JS: File = other("b.js", B, B_RUN);

/// The merge's tree beyond its own files.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    /// Whether directories can be listed.
    lists: bool,
}

impl RepoFiles for Repo<'_> {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let paths = self.files.iter().map(|(p, _)| p.to_string());
        self.lists
            .then(|| paths.filter(|p| is_in_dir(p, dir)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The merge, with the one side as ours, or as theirs if `swapped`.
fn versions<'a>(files: &[File<'a>], swapped: bool) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&[path, base, one, other, merged]| {
            let (ours, theirs) = if swapped { (other, one) } else { (one, other) };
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

/// Every finding but the review warnings, which don't fail `yonk check`.
fn check(files: &[File], repo: &[(&str, &str)], swapped: bool) -> Vec<Finding> {
    let repo = Repo {
        files: repo,
        lists: true,
    };
    let mut found = check_merge_in(&versions(files, swapped), &repo);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// Assert exactly one finding in both side orders, at `index`, that `run` comes
/// from the files `one` and `other` that the sides changed.
fn assert_found(
    name: &str,
    files: &[File],
    repo: &[(&str, &str)],
    index: &str,
    [one, other]: [&str; 2],
    effect: &str,
) {
    for swapped in [false, true] {
        let (ours, theirs) = if swapped { (other, one) } else { (one, other) };
        let want = Finding {
            path: Some(index.to_string()),
            kind: FindingKind::DuplicateDefinition,
            symbol: "run".to_string(),
            side: None,
            message: format!(
                "`{index}` has `export *` from both `{ours}`, where ours added an export `run`, \
                 and `{theirs}`, where theirs added one: the name is ambiguous, {effect}"
            ),
        };
        let found = check(files, repo, swapped);
        assert_eq!(found, [want], "{name}, swapped: {swapped}");
    }
}

fn assert_ts(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let homes = ["a.ts", "b.ts"];
    assert_found(name, files, repo, "index.ts", homes, "which doesn't compile");
}

fn assert_js(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let homes = ["a.js", "b.js"];
    assert_found(name, files, repo, "index.js", homes, "so importing it fails");
}

fn assert_silent(name: &str, files: &[File], repo: &[(&str, &str)]) {
    for swapped in [false, true] {
        assert_eq!(check(files, repo, swapped), [], "{name}, {swapped}");
    }
}

#[test]
fn reports_ts_export_star() {
    let files = [A_TS, B_TS, one("u.ts", NONE, USE)];
    assert_ts("the smallest case", &files, &[("index.ts", INDEX)]);
}

#[test]
fn reports_other_declarations_and_places() {
    let repo = [("index.ts", INDEX)];
    assert_ts("no importer", &[A_TS, B_TS], &repo);
    let interface = one("a.ts", A, "export const a = 1;\nexport interface run {}\n");
    let constant = other("b.ts", B, "export const b = 1;\nexport const run = 1;\n");
    assert_ts("an interface and a const", &[interface, constant], &repo);
    let private = "export const a = 1;\n\nfunction run() {\n  return 1;\n}\n";
    let exported = one("a.ts", private, A_RUN);
    assert_ts("only `export` is new", &[exported, B_TS], &repo);
    let extensions = "export * from './a.js';\nexport * from \"./b.js\";\n";
    assert_ts("`.js` for `.ts`", &[A_TS, B_TS], &[("index.ts", extensions)]);
}

#[test]
fn reports_an_index_the_merge_changed() {
    let before = "export * from './a';\n";
    let files = [A_TS, other("b.ts", "", B_RUN), other("index.ts", before, INDEX)];
    assert_ts("a new file and its line", &files, &[]);
    let longer = "export * from './a';\nexport * from './b';\nexport const c = 1;\n";
    let files = [A_TS, B_TS, one("index.ts", INDEX, longer)];
    assert_ts("something else in the index", &files, &[]);
    let files = [A_TS, B_TS, one("all.ts", INDEX, longer)];
    let homes = ["a.ts", "b.ts"];
    let effect = "which doesn't compile";
    assert_found("another name", &files, &[], "all.ts", homes, effect);
}

#[test]
fn reports_an_index_above_the_files() {
    let files = [
        one("src/lib/a.ts", A, A_RUN),
        other("src/lib/b/index.ts", B, B_RUN),
    ];
    let index = "export * from './lib/a';\nexport * from './lib/b';\n";
    let homes = ["src/lib/a.ts", "src/lib/b/index.ts"];
    let effect = "which doesn't compile";
    let repo = [("src/index.ts", index)];
    assert_found("above", &files, &repo, "src/index.ts", homes, effect);
}

#[test]
fn reports_one_finding_for_two_indexes() {
    let files = [A_TS, B_TS, one("all.ts", "", INDEX)];
    let homes = ["a.ts", "b.ts"];
    let effect = "which doesn't compile";
    let repo = [("index.ts", INDEX)];
    assert_found("two indexes", &files, &repo, "all.ts", homes, effect);
}

#[test]
fn reports_a_third_star_without_the_name() {
    let repo = [("index.ts", INDEX_C), ("c.ts", "export const c = 1;\n")];
    assert_ts("a third star", &[A_TS, B_TS], &repo);
}

#[test]
fn reports_javascript_that_imports_the_name() {
    let repo = [("index.js", INDEX)];
    assert_js("an import", &[A_JS, B_JS, one("u.js", NONE, USE)], &repo);
    assert_js("by the other side", &[A_JS, B_JS, other("u.js", NONE, USE)], &repo);
    let reexport = one("u.js", NONE, "export { run as go } from './index.js';\n");
    assert_js("a re-export", &[A_JS, B_JS, reexport], &repo);
}

#[test]
fn silent_when_the_index_exports_the_name_itself() {
    for own in [
        "export const run = 1;\n",
        "export { run } from './a';\n",
        "export { a as run } from './a';\n",
        "export * as run from './a';\n",
    ] {
        let index = format!("{INDEX}{own}");
        assert_silent(own, &[A_TS, B_TS], &[("index.ts", &index)]);
    }
}

#[test]
fn silent_when_both_lines_lead_to_one_declaration() {
    let a = one("a.ts", A, "export const a = 1;\nexport { run } from './c';\n");
    let b = other("b.ts", B, "export const b = 1;\nexport { run } from './c';\n");
    let c = ("c.ts", "export function run() {}\n");
    assert_silent("one origin", &[a, b], &[("index.ts", INDEX), c]);
    let twice = "export * from './a';\nexport * from './a.js';\n";
    assert_silent("one file twice", &[A_TS, B_TS], &[("index.ts", twice)]);
}

#[test]
fn silent_for_namespaces_packages_and_unknown_files() {
    let files = [A_TS, B_TS];
    for index in [
        "export * from './a';\nexport * as b from './b';\n",
        "export * from './a';\nexport * from 'b';\n",
        "export * from './a';\nexport * from './b';\nexport * from 'c';\n",
        "export * from './a';\nexport * from './b';\nexport * from './gone';\n",
        "export * from './a';\nexport * from '@/b';\n",
        "export * from './a';\nexport type * from './b';\n",
    ] {
        assert_silent(index, &files, &[("index.ts", index)]);
    }
    assert_silent("no index", &files, &[]);
    for swapped in [false, true] {
        let repo = Repo {
            files: &[("index.ts", INDEX)],
            lists: false,
        };
        let versions = versions(&[A_TS, B_TS, one("all.ts", "", INDEX)], swapped);
        assert_eq!(check_merge_in(&versions, &repo), [], "can't be listed");
        assert_eq!(check_merge(&versions), [], "no repository");
    }
}

#[test]
fn silent_for_default_exports() {
    let a = one("a.ts", A, "export const a = 1;\nexport default function run() {}\n");
    let b = other("b.ts", B, "export const b = 1;\nexport default function run() {}\n");
    let index = [("index.ts", INDEX)];
    assert_silent("both default", &[a, b], &index);
    assert_silent("one default", &[a, B_TS], &index);
}

#[test]
fn silent_when_one_side_was_broken_already() {
    let index = [("index.ts", INDEX)];
    let edited = A_RUN.replace('1', "3");
    let base_has_it = one("a.ts", A_RUN, &edited);
    assert_silent("base has one", &[base_has_it, B_TS], &index);
    let both = [
        one("a.ts", A, A_RUN),
        one("b.ts", B, B_RUN),
        other("c.ts", "", A_RUN),
    ];
    assert_silent("one side adds both", &both, &index);
    assert_silent("and a third", &both, &[("index.ts", INDEX_C)]);
    let third = [("index.ts", INDEX_C), ("c.ts", A_RUN)];
    assert_silent("a third star has it", &[A_TS, B_TS], &third);
    let nested = [("index.ts", INDEX_C), ("c.ts", "export * from './d';\n")];
    assert_silent("a third star may have it", &[A_TS, B_TS], &nested);
    let script = one("a.ts", "const a = 1;\n", A_RUN);
    assert_silent("base was no module", &[script, B_TS], &index);
    // The importer was there before, broken on the side without its export.
    let index = "export * from './a';\n";
    let files = [
        A_JS,
        B_JS,
        other("index.js", index, INDEX),
        ["u.js", NONE, USE, USE, USE],
        one("v.js", "", NONE),
    ];
    let broken = [
        A_JS,
        B_JS,
        one("index.js", index, INDEX),
        other("u.js", NONE, USE),
    ];
    assert_js("both import it, both can", &files, &[]);
    assert_silent("its side has no star to it", &broken, &[]);
}

#[test]
fn silent_when_only_one_side_adds_the_name() {
    let b = other("b.ts", B, "export const b = 2;\n");
    assert_silent("one side", &[A_TS, b], &[("index.ts", INDEX)]);
    let same = ["a.ts", A, A_RUN, A_RUN, A_RUN];
    assert_silent("the same in one file", &[same], &[("index.ts", INDEX)]);
    let gone = ["b.ts", B, B, B_RUN, B];
    assert_silent("the merge dropped it", &[A_TS, gone], &[("index.ts", INDEX)]);
}

#[test]
fn silent_for_javascript_that_never_imports_the_name() {
    let repo = [("index.js", INDEX)];
    assert_silent("no importer", &[A_JS, B_JS], &repo);
    let another = one("u.js", NONE, "import { a } from './index';\n\na.run();\n");
    assert_silent("another name", &[A_JS, B_JS, another], &repo);
    let direct = one("u.js", NONE, "import { run } from './a';\n\nrun();\n");
    assert_silent("from the file itself", &[A_JS, B_JS, direct], &repo);
}

#[test]
fn silent_when_unclear() {
    let files = [A_TS, B_TS];
    let ignored = "export * from './a';\n// @ts-ignore\nexport * from './b';\n";
    assert_silent("@ts-ignore", &files, &[("index.ts", ignored)]);
    let broken = "export * from './a';\nexport * from './b';\nexport const = ;\n";
    assert_silent("a syntax error", &files, &[("index.ts", broken)]);
    for beside in ["a.tsx", "a.d.ts", "b.ios.ts"] {
        assert_silent(beside, &files, &[("index.ts", INDEX), (beside, A)]);
    }
    let pattern = "export const a = 1;\nexport const { run } = { run: 1 };\n";
    let files = [one("a.ts", A, pattern), B_TS];
    assert_silent("destructured", &files, &[("index.ts", INDEX)]);
    let files = [A_JS, B_TS, one("u.js", NONE, USE)];
    assert_silent("mixed", &files, &[("index.ts", INDEX)]);
}

#[test]
fn silent_when_another_file_wins_over_a_directory() {
    let files = [
        one("a.ts", A, A_RUN),
        other("b/index.ts", B, B_RUN),
    ];
    for beside in ["b.ts", "b.d.ts", "b/package.json"] {
        assert_silent(beside, &files, &[("index.ts", INDEX), (beside, B)]);
    }
}
