//! TS/JS import blocks where one side only wrote `@/` before its import paths
//! and the other side edited the imports (bead `yonk-cw5k9.44`). Whole files,
//! both ways round.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn outcome(path: &str, [base, ours, theirs]: [&str; 3]) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new(path), base, ours, theirs, &opts).unwrap()
}

/// Both side orders, in each of the languages.
fn both_ways([base, ours, theirs]: [&str; 3]) -> Vec<(String, MergeOutcome)> {
    ["x.ts", "x.tsx", "x.js"]
        .into_iter()
        .flat_map(|p| {
            [
                (format!("{p} ours"), outcome(p, [base, ours, theirs])),
                (format!("{p} theirs"), outcome(p, [base, theirs, ours])),
            ]
        })
        .collect()
}

#[track_caller]
fn assert_clean(files: [&str; 3], want: &str) {
    for (at, got) in both_ways(files) {
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()), "{at}");
    }
}

#[track_caller]
fn assert_conflict(files: [&str; 3]) {
    for (at, got) in both_ways(files) {
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{at}: {got:?}"
        );
    }
}

/// `text` with each `(from, to)` replaced; every `from` must be there once.
#[track_caller]
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
        text.replace(from, to)
    })
}

const BASE: &str = "\
import { useQuery } from 'query-kit'

import { fetchJson, postJson } from 'lib/http'
import { LABELS } from 'lib/labels'
import { Button } from 'widgets/Button'
import { boatKeys } from './keys'

export function load(id) {
  return useQuery(boatKeys.one(id), () => fetchJson(id, postJson))
}

export function title(boat) {
  return LABELS[boat.kind]
}

export function row(boat) {
  return Button(boat.name)
}
";

/// The other spelling, with the block regrouped. The new blank line keeps
/// `merge_imports` out of it, which would take each new path as a new module.
const ALIASED: &str = "\
import { useQuery } from 'query-kit'

import { boatKeys } from './keys'

import { Button } from '@/widgets/Button'
import { fetchJson, postJson } from '@/lib/http'
import { LABELS } from '@/lib/labels'

export function load(id) {
  return useQuery(boatKeys.one(id), () => fetchJson(id, postJson))
}

export function title(boat) {
  return LABELS[boat.kind]
}

export function row(boat) {
  return Button(boat.name)
}
";

const KEYS: &str = "import { boatKeys } from './keys'\n";
const LABELS: &str = "import { LABELS } from 'lib/labels'\n";
const NEW_LABELS: &str = "import { LABELS } from '@/lib/labels'\n";
const TITLE: &str = "LABELS[boat.kind]";
const ROW: &str = "Button(boat.name)";

/// `text` with `line` added below `near`.
#[track_caller]
fn below(text: &str, near: &str, line: &str) -> String {
    edit(text, &[(near, &format!("{near}{line}"))])
}

#[test]
fn edits_go_into_the_new_spelling() {
    // A name, a package import and a relative one are new, and the last use of
    // `LABELS` is gone with its import.
    let edits = [
        (KEYS, "import { boatKeys } from './keys'\nimport { kindOf } from './kinds'\n"),
        (TITLE, "kindOf(boat, clsx)"),
        (ROW, "Button(boat.name, putJson)"),
        (
            "import { useQuery } from 'query-kit'\n",
            "import { useQuery } from 'query-kit'\nimport { clsx } from 'clsx'\n",
        ),
    ];
    let names = ("fetchJson, postJson }", "fetchJson, postJson, putJson }");
    let theirs = edit(&edit(BASE, &edits), &[names, (LABELS, "")]);
    let want = edit(&edit(ALIASED, &edits), &[names, (NEW_LABELS, "")]);
    assert_clean([BASE, ALIASED, &theirs], &want);
}

#[test]
fn a_new_import_from_a_folder_with_the_new_spelling_gets_it() {
    let added = "import { Icon } from 'widgets/Icon'\n";
    let button = "import { Button } from 'widgets/Button'\n";
    let theirs = edit(&below(BASE, button, added), &[(ROW, "Icon(boat.name)")]);
    let button = "import { Button } from '@/widgets/Button'\n";
    let added = "import { Icon } from '@/widgets/Icon'\n";
    let want = edit(&below(ALIASED, button, added), &[(ROW, "Icon(boat.name)")]);
    assert_clean([BASE, ALIASED, &theirs], &want);
}

#[test]
fn an_import_both_sides_add_is_kept_once_in_the_new_spelling() {
    let ours = below(ALIASED, NEW_LABELS, "import { Icon } from '@/widgets/Icon'\n");
    let ours = edit(&ours, &[(TITLE, "Icon(boat.kind)")]);
    let theirs = below(BASE, LABELS, "import { Icon } from 'widgets/Icon'\n");
    let theirs = edit(&theirs, &[(ROW, "Icon(boat.name)")]);
    let want = edit(&ours, &[(ROW, "Icon(boat.name)")]);
    assert_clean([BASE, &ours, &theirs], &want);
}

#[test]
fn names_both_sides_add_to_one_statement_are_joined() {
    let names = "{ LABELS }";
    let ours = edit(ALIASED, &[(names, "{ LABELS, plural }"), (TITLE, "plural(boat)")]);
    let theirs = edit(BASE, &[(names, "{ LABELS, short }"), (ROW, "short(boat)")]);
    let want = edit(
        &ours,
        &[("{ LABELS, plural }", "{ LABELS, plural, short }"), (ROW, "short(boat)")],
    );
    assert_clean([BASE, &ours, &theirs], &want);
}

/// The blank line above a removed statement still separates the groups.
#[test]
fn a_removed_import_leaves_its_blank_line() {
    let button = "import { Button } from 'widgets/Button'\n";
    let theirs = edit(BASE, &[(button, ""), (ROW, "boat.name")]);
    let button = "import { Button } from '@/widgets/Button'\n";
    let want = edit(ALIASED, &[(button, ""), (ROW, "boat.name")]);
    assert!(want.contains("'./keys'\n\nimport { fetchJson"), "{want}");
    assert_clean([BASE, ALIASED, &theirs], &want);
}

/// A side that adds one relative import, which every conflict below would
/// merge with [`ALIASED`].
fn with_kinds() -> String {
    let text = below(BASE, KEYS, "import { kindOf } from './kinds'\n");
    edit(&text, &[(TITLE, "LABELS[kindOf(boat)]")])
}

#[test]
fn a_relative_import_is_added_beside_its_neighbour() {
    let want = below(ALIASED, KEYS, "import { kindOf } from './kinds'\n");
    let want = edit(&want, &[(TITLE, "LABELS[kindOf(boat)]")]);
    assert_clean([BASE, ALIASED, &with_kinds()], &want);
}

/// `src/` can be a folder that moved.
#[test]
fn another_prefix_conflicts() {
    let ours = ALIASED.replace("'@/", "'src/");
    assert_conflict([BASE, &ours, &with_kinds()]);
}

#[test]
fn a_path_that_moved_beside_the_new_spelling_conflicts() {
    for to in ["@/ui/Button", "@/lib/widgets/Button", "ui/Button"] {
        let ours = edit(ALIASED, &[("@/widgets/Button", to)]);
        assert_conflict([BASE, &ours, &with_kinds()]);
    }
}

#[test]
fn a_path_the_other_side_moved_conflicts() {
    let theirs = edit(&with_kinds(), &[("widgets/Button", "widgets/base/Button")]);
    assert_conflict([BASE, ALIASED, &theirs]);
}

/// Some imports of the folder still have the old spelling.
#[test]
fn a_folder_in_both_spellings_conflicts() {
    let ours = edit(ALIASED, &[("@/lib/labels", "lib/labels")]);
    assert_conflict([BASE, &ours, &with_kinds()]);
}

/// `@/query-kit` can be a wrapper around the package. It is one side's change
/// either way, until the other side wants something new from the package.
#[test]
fn a_name_without_a_folder_that_got_the_prefix() {
    let path = ("'query-kit'", "'@/query-kit'");
    let ours = edit(ALIASED, &[path]);
    let kinds = with_kinds();
    let want = below(&ours, KEYS, "import { kindOf } from './kinds'\n");
    let want = edit(&want, &[(TITLE, "LABELS[kindOf(boat)]")]);
    assert_clean([BASE, &ours, &kinds], &want);
    for edits in [
        // A new name from it, a new path below it, a new use of an old name.
        [("{ useQuery }", "{ useQuery, skip }"), (ROW, "skip(boat)")],
        [
            (LABELS, "import { LABELS } from 'lib/labels'\nimport { skip } from 'query-kit/skip'\n"),
            (ROW, "skip(boat)"),
        ],
        [(ROW, "useQuery(boat)"), ("load(id)", "load(id, _)")],
    ] {
        assert_conflict([BASE, &ours, &edit(&kinds, &edits)]);
    }
}

#[test]
fn one_name_from_two_modules_conflicts() {
    let ours = below(ALIASED, NEW_LABELS, "import { Icon } from '@/widgets/Icon'\n");
    let ours = edit(&ours, &[(TITLE, "Icon(boat.kind)")]);
    let theirs = below(BASE, LABELS, "import { Icon } from 'lib/icons'\n");
    let theirs = edit(&theirs, &[(ROW, "Icon(boat.name)")]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_removed_import_that_new_code_uses_conflicts() {
    // The side with the old spelling removed it.
    let ours = edit(ALIASED, &[(ROW, "Button(LABELS.name)")]);
    let theirs = edit(BASE, &[(LABELS, ""), (TITLE, "boat.kind")]);
    assert_conflict([BASE, &ours, &theirs]);
    // The side with the new one did.
    let ours = edit(ALIASED, &[(NEW_LABELS, ""), (TITLE, "boat.kind")]);
    let theirs = edit(BASE, &[(ROW, "Button(LABELS.name)")]);
    let theirs = below(&theirs, KEYS, "import { kindOf } from './kinds'\n");
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_new_import_from_a_module_the_other_side_removed_conflicts() {
    let ours = edit(ALIASED, &[(NEW_LABELS, ""), (TITLE, "boat.kind")]);
    let theirs = below(BASE, LABELS, "import type { Label } from 'lib/labels'\n");
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_changed_statement_the_other_side_removed_conflicts() {
    let ours = edit(ALIASED, &[(NEW_LABELS, ""), (TITLE, "boat.kind")]);
    let theirs = edit(BASE, &[("{ LABELS }", "{ LABELS, short }"), (ROW, "short(boat)")]);
    assert_conflict([BASE, &ours, &theirs]);
}

/// Both sides show the icon in one function, in different places: a merge
/// would show it twice.
#[test]
fn an_import_both_sides_add_for_one_function_conflicts() {
    let base = edit(BASE, &[(ROW, "[\n    boat.a,\n    boat.b,\n    Button(boat),\n  ]")]);
    let ours = edit(ALIASED, &[(ROW, "[\n    Icon(boat),\n    boat.a,\n    boat.b,\n    Button(boat),\n  ]")]);
    let ours = below(&ours, NEW_LABELS, "import { Icon } from '@/widgets/Icon'\n");
    let theirs = edit(&base, &[("Button(boat),\n", "Button(boat),\n    Icon(boat),\n")]);
    let theirs = below(&theirs, LABELS, "import { Icon } from 'widgets/Icon'\n");
    assert_conflict([&base, &ours, &theirs]);
}

#[test]
fn new_code_that_names_the_old_spelling_conflicts() {
    for path in ["lib/http", "lib/other"] {
        let theirs = format!("{}\njest.mock('{path}')\n", with_kinds());
        assert_conflict([BASE, ALIASED, &theirs]);
    }
}

#[test]
fn a_new_import_from_an_unknown_folder_conflicts() {
    let theirs = below(
        &with_kinds(),
        LABELS,
        "import { useFoo } from 'state/foo'\n",
    );
    let theirs = edit(&theirs, &[(ROW, "useFoo(boat)")]);
    assert_conflict([BASE, ALIASED, &theirs]);
}

#[test]
fn a_comment_in_the_block_conflicts() {
    let with = |text: &str, near: &str| edit(text, &[(near, &format!("// Names.\n{near}"))]);
    let theirs = with(&with_kinds(), LABELS);
    assert_conflict([&with(BASE, LABELS), &with(ALIASED, NEW_LABELS), &theirs]);
}

#[test]
fn a_block_both_sides_respell_conflicts() {
    let theirs = with_kinds().replace("'widgets/", "'@/widgets/");
    assert_conflict([BASE, ALIASED, &theirs]);
}

/// The new alias is the same thing from the same module, so it goes into the
/// new spelling, unless new code uses the old name.
#[test]
fn a_new_alias_goes_into_the_new_spelling() {
    let edits = [("{ Button }", "{ Button as Push }"), (ROW, "Push(boat.name)")];
    let theirs = edit(&with_kinds(), &edits);
    let want = below(ALIASED, KEYS, "import { kindOf } from './kinds'\n");
    let want = edit(&want, &[(TITLE, "LABELS[kindOf(boat)]")]);
    assert_clean([BASE, ALIASED, &theirs], &edit(&want, &edits));
    let ours = format!("{ALIASED}\nexport function add() {{\n  return Button('add')\n}}\n");
    assert_conflict([BASE, &ours, &theirs]);
}

/// The old name now stands for another export.
#[test]
fn a_name_that_means_something_else_conflicts() {
    let theirs = edit(&with_kinds(), &[("{ Button }", "{ Push as Button }")]);
    assert_conflict([BASE, ALIASED, &theirs]);
}

#[test]
fn a_reordered_block_conflicts() {
    let theirs = below(&edit(&with_kinds(), &[(LABELS, "")]), KEYS, LABELS);
    assert_conflict([BASE, ALIASED, &theirs]);
}
