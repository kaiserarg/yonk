//! TS/JS import blocks that both sides edited in different ways (bead
//! `yonk-cw5k9.5`): names added to one list, a new module path, a sorted
//! block. Whole files, both ways round.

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
        // Plain JavaScript has no `import type`.
        .filter(|p| *p != "x.js" || !base.contains("import type"))
        .flat_map(|p| {
            [
                (format!("{p} ours"), outcome(p, [base, ours, theirs])),
                (format!("{p} theirs"), outcome(p, [base, theirs, ours])),
            ]
        })
        .collect()
}

fn assert_clean(files: [&str; 3], want: &str) {
    for (at, got) in both_ways(files) {
        assert_eq!(got, MergeOutcome::Clean(want.to_owned()), "{at}");
    }
}

fn assert_conflict(files: [&str; 3]) {
    for (at, got) in both_ways(files) {
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{at}: {got:?}"
        );
    }
}

/// `text` with each `(from, to)` replaced; every `from` must be there once.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert_eq!(text.matches(from).count(), 1, "{from:?} in {text}");
        text.replace(from, to)
    })
}

const BASE: &str = "\
import { useState } from \"react\";
import type { Ref } from \"react\";

import Panel from \"@app/old/Panel\";
import { b, a } from \"@app/lib\";
import type { Shape } from \"@app/types\";
import type { Size } from \"@app/types\";

import { Picker } from \"@app/old/Picker\";

export function view(ref: Ref, shape: Shape, size: Size) {
  const [open] = useState(a);
  return [Panel, Picker, b, open, ref, shape, size];
}

export function last() {
  return 1;
}
";

/// The other side sorted the block, dropped its blank lines and joined the
/// two `import type` lines from one module.
const SORTED: &str = "\
import { a, b } from \"@app/lib\";
import Panel from \"@app/old/Panel\";
import { Picker } from \"@app/old/Picker\";
import type { Shape, Size } from \"@app/types\";
import type { Ref } from \"react\";
import { useState } from \"react\";

export function view(ref: Ref, shape: Shape, size: Size) {
  const [open] = useState(a);
  return [Panel, Picker, b, open, ref, shape, size];
}

export function last() {
  return 1;
}
";

const PANEL: (&str, &str) = ("@app/old/Panel", "@app/panels/Panel");
const PICKER: (&str, &str) = ("@app/old/Picker", "@app/web/Picker");

#[test]
fn new_paths_go_into_a_sorted_block() {
    let ours = edit(BASE, &[PANEL, PICKER]);
    assert_clean([BASE, &ours, SORTED], &edit(SORTED, &[PANEL, PICKER]));
}

#[test]
fn an_edited_function_may_keep_its_old_use() {
    let ours = edit(BASE, &[PANEL]);
    let new_line = (
        "  const [open] = useState(a);\n",
        "  const [open] = useState(a);\n  console.log(open);\n",
    );
    let theirs = edit(SORTED, &[new_line]);
    assert_clean([BASE, &ours, &theirs], &edit(&theirs, &[PANEL]));
}

#[test]
fn the_sorted_side_keeps_its_quotes() {
    let ours = edit(BASE, &[PANEL, PICKER]);
    let theirs = SORTED.replace('"', "'");
    assert_clean([BASE, &ours, &theirs], &edit(&theirs, &[PANEL, PICKER]));
}

/// The shape of the vscode files, with one kind of line ending.
#[test]
fn names_added_to_one_list_are_joined() {
    let tail = "\nexport const tail = 1;\n";
    let file = |names: &str| format!("import {{ {names} }} from './keys';\n{tail}");
    assert_clean(
        [&file("M, S"), &file("D, M, S"), &file("C, M, P, S")],
        &file("C, D, M, P, S"),
    );
}

#[test]
fn a_name_in_both_new_imports_is_imported_once() {
    let base = "import { z } from './z';\n\nexport const tail = z;\n";
    let with = |names: &str| format!("import {{ {names} }} from './keys';\n{base}");
    assert_clean([base, &with("D, S"), &with("C, S")], &with("C, D, S"));
}

/// One side also converted the file to CRLF, as in the vscode merges.
#[test]
fn line_endings_never_double_a_name() {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let base = "import { z } from './z';\n\nexport const tail = z;\n";
    let with = |names: &str| format!("import {{ {names} }} from './keys';\n{base}");
    assert_clean(
        [base, &with("D, S"), &crlf(&with("C, S"))],
        &crlf(&with("C, D, S")),
    );
    // A new path and a sorted block in the other line endings.
    let ours = edit(BASE, &[PANEL]);
    let want = crlf(&edit(SORTED, &[PANEL]));
    assert_clean([BASE, &ours, &crlf(SORTED)], &want);
}

/// The shape of the cal.com file.
#[test]
fn new_paths_go_into_a_sorted_block_with_an_added_name() {
    let ours = edit(BASE, &[PANEL, PICKER]);
    let added = [
        ("{ a, b }", "{ a, b, extra }"),
        ("return 1", "return extra"),
    ];
    let theirs = edit(SORTED, &added);
    assert_clean([BASE, &ours, &theirs], &edit(&theirs, &[PANEL, PICKER]));
}

/// The imports of the sentry file, without the type that its other side
/// rewrote.
#[test]
fn a_name_added_beside_a_removed_import_merges() {
    let base = "\
import { a } from './a';
import type { M } from './m';
import { old } from './old';

export function one(m: M) {
  return old(a, m);
}

export function two() {
  return 2;
}
";
    let old = "import { old } from './old';\n";
    let kind = "import type { Kind } from './types';\n";
    let uses_kind = ("two() {", "two(kind?: Kind) {");
    let ours = edit(base, &[(old, &format!("{old}{kind}")), uses_kind]);
    let near = "import type { M }";
    let neu = format!("import {{ neu }} from './b';\n{near}");
    let theirs = edit(base, &[(old, ""), (near, &neu), ("old(a", "neu(a")]);
    let want = edit(&ours, &[(old, ""), (near, &neu), ("old(a", "neu(a")]);
    assert_clean([base, &ours, &theirs], &want);
}

/// The imports of the continue file. Which of the two comes first may depend
/// on the side order.
#[test]
fn different_imports_added_at_one_place_are_both_kept() {
    let base = "\
import { a } from './a';
import { z } from './z';

export function one() {
  return a;
}

export function two() {
  return z;
}
";
    let near = "import { z }";
    let (m, n) = ("import { m } from './m';\n", "import { n } from './n';\n");
    let ours = edit(
        base,
        &[(near, &format!("{m}{near}")), ("return a", "return a + m")],
    );
    let theirs = edit(
        base,
        &[(near, &format!("{n}{near}")), ("return z", "return z + n")],
    );
    for (at, got) in both_ways([base, &ours, &theirs]) {
        let MergeOutcome::Clean(text) = got else {
            panic!("{at}: {got:?}");
        };
        // `edit` also checks that each is there exactly once.
        let rest = edit(&text, &[(m, ""), (n, "")]);
        let uses = [("return a", "return a + m"), ("return z", "return z + n")];
        assert_eq!(rest, edit(base, &uses), "{at}");
    }
}

#[test]
fn two_paths_for_one_name_conflict() {
    let ours = edit(BASE, &[PANEL]);
    let theirs = edit(SORTED, &[("@app/old/Panel", "@app/other/Panel")]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn two_aliases_for_one_name_conflict() {
    let was = "{ Picker }";
    let ours = edit(BASE, &[(was, "{ Picker as P }"), ("Picker,", "P,")]);
    let theirs = edit(SORTED, &[(was, "{ Picker as Q }"), ("Picker,", "Q,")]);
    assert_conflict([BASE, &ours, &theirs]);
}

/// The path side's name got an alias on the sorted side.
#[test]
fn a_new_path_and_a_new_alias_conflict() {
    let ours = edit(BASE, &[PICKER]);
    let theirs = edit(SORTED, &[("{ Picker }", "{ Picker as Q }")]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_removed_name_the_other_side_starts_to_use_conflicts() {
    let ours = edit(BASE, &[PANEL, ("return 1", "return b")]);
    let theirs = edit(SORTED, &[("{ a, b }", "{ a }"), ("Picker, b,", "Picker,")]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_removed_statement_with_a_new_path_conflicts() {
    let ours = edit(BASE, &[PANEL]);
    let theirs = edit(
        SORTED,
        &[
            ("import Panel from \"@app/old/Panel\";\n", ""),
            ("[Panel, ", "["),
        ],
    );
    assert_conflict([BASE, &ours, &theirs]);
}

/// One side also moved the import with the new path. Not covered: when a side
/// only swaps the two, and no blank line follows them, `merge_imports` answers
/// first and its clean result can lose the swap.
#[test]
fn reordered_side_effect_imports_conflict() {
    let base = "import './one';\nimport './two';\n\nimport { a } from './old';\n\na();\n";
    let ours = edit(base, &[("./old", "./new")]);
    let theirs = "import { a } from './old';\nimport './two';\nimport './one';\n\na();\n";
    assert_conflict([base, &ours, theirs]);
}

#[test]
fn a_name_added_from_the_old_path_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    // In the same statement, and in one of its own.
    let same = edit(SORTED, &[("{ Picker }", "{ Picker, Row }")]);
    let old = "import { Picker } from \"@app/old/Picker\";\n";
    let own = edit(
        SORTED,
        &[(
            old,
            &format!("{old}import type {{ Row }} from \"@app/old/Picker\";\n"),
        )],
    );
    assert_conflict([BASE, &ours, &same]);
    assert_conflict([BASE, &ours, &own]);
}

/// The whole folder may have moved, not only the module with the new path.
#[test]
fn a_new_import_from_the_folder_the_other_side_left_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    let old = "import { Picker } from \"@app/old/Picker\";\n";
    let added = format!("{old}import {{ Row }} from \"@app/old/Row\";\n");
    let theirs = edit(SORTED, &[(old, &added)]);
    assert_conflict([BASE, &ours, &theirs]);
}

/// So may a folder inside it, its index file, or a folder named after the
/// module itself.
#[test]
fn a_new_import_from_below_the_folder_the_other_side_left_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    let old = "import { Picker } from \"@app/old/Picker\";\n";
    for path in ["@app/old/sub/Row", "@app/old", "@app/old/Picker/Row"] {
        let added = format!("{old}import {{ Row }} from \"{path}\";\n");
        let theirs = edit(SORTED, &[(old, &added)]);
        assert_conflict([BASE, &ours, &theirs]);
    }
    // A module at the top of its package, and a folder named after it.
    let ours = edit(BASE, &[("@app/lib", "@app/new-lib")]);
    let near = "import Panel from";
    let added = format!("import {{ Row }} from \"@app/lib/Row\";\n{near}");
    let theirs = edit(SORTED, &[(near, &added)]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_new_import_from_another_folder_merges() {
    let ours = edit(BASE, &[PICKER]);
    let old = "import { Picker } from \"@app/old/Picker\";\n";
    let added = format!("{old}import {{ Row }} from \"@app/rows/Row\";\n");
    let theirs = edit(SORTED, &[(old, &added)]);
    assert_clean([BASE, &ours, &theirs], &edit(&theirs, &[PICKER]));
}

/// With new relative paths the file itself may have moved, and then every
/// relative path the other side adds is wrong.
#[test]
fn a_new_relative_import_beside_changed_relative_paths_conflicts() {
    let relative = |text: &str| text.replace("@app/old/", "./");
    let (base, sorted) = (relative(BASE), relative(SORTED));
    let moved = [("./Panel", "../ui/Panel"), ("./Picker", "../ui/Picker")];
    let ours = edit(&base, &moved);
    assert_clean([&base, &ours, &sorted], &edit(&sorted, &moved));
    let old = "import { Picker } from \"./Picker\";\n";
    let added = format!("{old}import {{ Row }} from \"./rows/Row\";\n");
    let theirs = edit(&sorted, &[(old, &added)]);
    assert_conflict([&base, &ours, &theirs]);
}

/// Both sides only changed paths, one of them to the path the other left. The
/// two `import type` lines keep `merge_imports` out of it.
#[test]
fn a_name_moved_to_the_path_the_other_side_left_conflicts() {
    let old = [PANEL.0, PICKER.0];
    let block = BASE.replace("\n\nimport", "\nimport");
    let near = "import { b, a } from \"@app/lib\";\n";
    let base = edit(&block, &[(near, "")]);
    let base = base.replacen("import { Picker", &format!("{near}import {{ Picker"), 1);
    let ours = edit(&base, &[(old[1], PICKER.1)]);
    let theirs = edit(&base, &[("@app/lib", old[1])]);
    assert_conflict([&base, &ours, &theirs]);
    // Two paths that have nothing to do with each other are both taken.
    let theirs = edit(&base, &[("@app/lib", "@app/new-lib")]);
    let want = edit(&theirs, &[(old[1], PICKER.1)]);
    assert_clean([&base, &ours, &theirs], &want);
}

/// Both sides only changed paths, one of them into the folder the other left:
/// that whole folder may have moved.
#[test]
fn a_path_changed_into_the_folder_the_other_side_left_conflicts() {
    let block = BASE.replace("\n\nimport", "\nimport");
    let near = "import { b, a } from \"@app/lib\";\n";
    let base = edit(&block, &[(near, "")]);
    let base = base.replacen("import { Picker", &format!("{near}import {{ Picker"), 1);
    let ours = edit(&base, &[PICKER]);
    for into in ["@app/old/lib", "@app/old/sub/lib", "@app/old"] {
        let theirs = edit(&base, &[("@app/lib", into)]);
        assert_conflict([&base, &ours, &theirs]);
    }
}

/// The result would import from one module in two statements.
#[test]
fn a_name_added_from_the_new_path_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    let old = "import { Picker } from \"@app/old/Picker\";\n";
    let added = format!("{old}import {{ Row }} from \"{}\";\n", PICKER.1);
    let theirs = edit(SORTED, &[(old, &added)]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn new_code_that_uses_a_name_with_a_new_path_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    let new_function = format!("{SORTED}\nexport function more() {{\n  return Picker;\n}}\n");
    let new_line = edit(SORTED, &[("return 1", "return Picker")]);
    // Every line of the new function is an old line.
    let renamed = edit(SORTED, &[("function view(", "function show(")]);
    for theirs in [new_function, new_line, renamed] {
        assert_conflict([BASE, &ours, &theirs]);
    }
}

#[test]
fn new_code_that_names_the_old_path_conflicts() {
    let ours = edit(BASE, &[PICKER]);
    let theirs = format!("{SORTED}\njest.mock('{}');\n", PICKER.0);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn new_code_of_the_path_side_that_uses_a_changed_name_conflicts() {
    let ours = edit(BASE, &[PICKER, ("return 1", "return extra")]);
    let theirs = edit(SORTED, &[("{ a, b }", "{ a, b, extra }")]);
    assert_conflict([BASE, &ours, &theirs]);
}

#[test]
fn a_name_added_beside_a_new_path_conflicts() {
    let ours = edit(BASE, &[PICKER, ("{ b, a }", "{ b, a, c }")]);
    assert_conflict([BASE, &ours, SORTED]);
}

#[test]
fn an_import_attribute_conflicts() {
    let with = |text: &str| {
        let old = "import Panel from \"@app/old/Panel\"";
        edit(text, &[(old, &format!("{old} with {{ type: \"json\" }}"))])
    };
    let base = with(BASE);
    assert_conflict([&base, &edit(&base, &[PICKER]), &with(SORTED)]);
}

#[test]
fn a_comment_inside_the_braces_conflicts() {
    let with = |text: &str| edit(text, &[("{ Picker }", "{ /* main */ Picker }")]);
    let base = with(BASE);
    assert_conflict([&base, &edit(&base, &[PICKER]), &with(SORTED)]);
}

/// Two sides that made the same edit to the imports and differ in blank lines
/// only.
const PLAIN: &str = "\
import type Client from \"client\";

import { State } from \"./store/State\";

export interface Service {
  start(id: string): State;
}

export function first(client: Client) {
  return client;
}

export function last() {
  return 1;
}
";
const STATE: (&str, &str) = ("import { State }", "import type { State }");
const NO_BLANK: (&str, &str) = ("\"client\";\n\n", "\"client\";\n");
const FIRST: (&str, &str) = ("return client;", "return [client];");
const LAST: (&str, &str) = ("return 1;", "return 2;");

#[test]
fn one_edit_on_both_sides_merges_when_one_also_dropped_a_blank_line() {
    let ours = edit(PLAIN, &[STATE, FIRST]);
    let theirs = edit(PLAIN, &[STATE, NO_BLANK, LAST]);
    assert_clean([PLAIN, &ours, &theirs], &edit(&theirs, &[FIRST]));
}

#[test]
fn one_new_order_on_both_sides_merges_when_the_blank_lines_differ() {
    let body = "\
export function first(client: Client) {
  return [client, log, State];
}

export function last(): Service {
  return 1;
}
";
    let client = "import type Client from \"client\";\n";
    let log = "import log from \"@app/log\";\n";
    let state = "import { State } from \"./store/State\";\n";
    let service = "import type { Service } from \"./Service\";\n";
    let base = format!("{client}\n{log}\n{state}{service}\n{body}");
    let logger = "const logger = log.child();\n\n";
    let ours = format!("{log}{client}\n{state}{service}\n{logger}{body}");
    let theirs = format!("{log}{client}{state}{service}\n{body}");
    let theirs = edit(&theirs, &[LAST]);
    let want = format!("{log}{client}{state}{service}\n{logger}{body}");
    assert_clean([&base, &ours, &theirs], &edit(&want, &[LAST]));
}

/// The nearest case: one side's statement also has another name.
#[test]
fn nearly_one_edit_with_different_blank_lines_conflicts() {
    let ours = edit(PLAIN, &[("import { State }", "import type { Mode, State }")]);
    let theirs = edit(PLAIN, &[STATE, NO_BLANK]);
    assert_conflict([PLAIN, &ours, &theirs]);
}

#[test]
fn blank_lines_that_both_sides_changed_conflict() {
    let ours = edit(PLAIN, &[STATE, ("\"client\";\n\n", "\"client\";\n\n\n")]);
    let theirs = edit(PLAIN, &[STATE, NO_BLANK]);
    assert_conflict([PLAIN, &ours, &theirs]);
}

/// One side put a blank line between the directive and its statement: both
/// edits of blank lines together must not be taken.
#[test]
fn blank_lines_around_a_directive_conflict() {
    let directive = "// eslint-disable-next-line import/no-cycle\n";
    let base = edit(PLAIN, &[(STATE.0, &format!("{directive}{}", STATE.0))]);
    let ours = edit(&base, &[STATE, NO_BLANK]);
    let apart = format!("{directive}\n");
    let theirs = edit(&base, &[STATE, (directive, &apart)]);
    assert_conflict([&base, &ours, &theirs]);
}
