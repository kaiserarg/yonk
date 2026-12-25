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

/// Until line endings merge (bead `yonk-hiywb`) this may conflict, but a clean
/// result must have each name once.
#[test]
fn line_endings_never_double_a_name() {
    let base = "import { z } from './z';\n\nexport const tail = z;\n";
    let with = |names: &str| format!("import {{ {names} }} from './keys';\n{base}");
    let theirs = with("C, S").replace('\n', "\r\n");
    for (at, got) in both_ways([base, &with("D, S"), &theirs]) {
        if let MergeOutcome::Clean(text) = got {
            for name in ["C", "D", "S"] {
                let is_name = |w: &&str| *w == name;
                let n = text.split(|c: char| !c.is_alphanumeric()).filter(is_name);
                assert_eq!(n.count(), 1, "{at}: {name} in {text}");
            }
        }
    }
    // The new rule itself: a re-sorted block in the other line endings.
    let (ours, theirs) = (edit(BASE, &[PANEL]), SORTED.replace('\n', "\r\n"));
    for (at, got) in both_ways([BASE, &ours, &theirs]) {
        if let MergeOutcome::Clean(text) = got {
            assert_eq!(text.matches("import Panel").count(), 1, "{at}: {text}");
            assert!(text.contains(PANEL.1), "{at}: {text}");
        }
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

/// Beside a new path. `merge_imports` still takes ours' order when nothing but
/// the order changed, or a name was added.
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
