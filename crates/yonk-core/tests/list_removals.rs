//! A JSX child one side put under a condition, next to a child the other side
//! added, and removals from lists that stay a conflict (bead yonk-cw5k9.10).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const JSX: &[&str] = &["a.tsx", "a.jsx"];
const TS: &[&str] = &["a.ts", "a.tsx"];

fn merge(path: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, texts) in [
                ("as is", [base, ours, theirs]),
                ("swapped", [base, theirs, ours]),
            ] {
                check(&format!("{path}, {order}, {diff:?}"), merge(path, texts, diff));
            }
        }
    }
}

fn assert_clean(paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A component whose toolbar holds `children` between two others.
fn bar(children: &str) -> String {
    format!(
        "export function Bar({{id, compact, edit}}) {{\n  return (\n    <Row gap=\"sm\">\n      <Star id={{id}} />\n{children}      <Close />\n    </Row>\n  );\n}}\n"
    )
}

const CHILD: &str = "      {edit(id)}\n";
const GUARDED: &str = "      {!compact && edit(id)}\n";
const EXPORT: &str = "      <Export id={id}>\n        <Icon name=\"down\" />\n      </Export>\n";
const HISTORY: &str = "      {id && (\n        <History of={id} />\n      )}\n";

fn conflict_between(ours: &[&str], theirs: &[&str]) {
    let [b, o, t] = [bar(CHILD), bar(&ours.concat()), bar(&theirs.concat())];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_child_added_below_a_rewritten_one_stays_below() {
    let [b, o, t, want] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()),
        bar(&[CHILD, HISTORY].concat()),
        bar(&[EXPORT, GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

#[test]
fn a_child_added_above_a_rewritten_one_stays_above() {
    let [b, o, t, want] = [
        bar(CHILD),
        bar(&[GUARDED, EXPORT].concat()),
        bar(&[HISTORY, CHILD].concat()),
        bar(&[HISTORY, GUARDED, EXPORT].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// The function's unit can start with the end of the type above it.
#[test]
fn a_type_above_the_component_does_not_matter() {
    let file = |children: &str| {
        let bar = bar(children).replace("edit})", "edit}: Props)");
        format!("import {{Row}} from './row';\n\ntype Props = {{\n  id: string;\n  compact: boolean;\n  edit: (id: string) => void;\n}};\n\n{bar}")
    };
    let [b, o, t, want] = [
        file(CHILD),
        file(&[EXPORT, GUARDED].concat()),
        file(&[CHILD, HISTORY].concat()),
        file(&[EXPORT, GUARDED, HISTORY].concat()),
    ];
    assert_clean(&["a.tsx"], [&b, &o, &t], &want);
}

#[test]
fn a_changed_expression_conflicts() {
    conflict_between(&[EXPORT, "      {!compact && edit(id, 1)}\n"], &[CHILD, HISTORY]);
}

#[test]
fn a_removed_expression_conflicts() {
    conflict_between(&[EXPORT], &[CHILD, HISTORY]);
}

#[test]
fn another_operator_conflicts() {
    conflict_between(&[EXPORT, "      {compact || edit(id)}\n"], &[CHILD, HISTORY]);
}

#[test]
fn a_child_between_the_rewritten_one_and_the_new_one_conflicts() {
    conflict_between(&[GUARDED, EXPORT], &[CHILD, HISTORY]);
}

#[test]
fn children_added_on_both_sides_of_the_rewritten_one_conflict() {
    conflict_between(&[EXPORT, GUARDED], &["      <Undo />\n", CHILD, HISTORY]);
}

#[test]
fn an_element_both_sides_add_conflicts() {
    let same = "      <p>\n        <Export id={id} />\n      </p>\n";
    conflict_between(&[EXPORT, GUARDED], &[CHILD, same]);
}

#[test]
fn a_new_child_that_uses_the_expression_conflicts() {
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      <p>{edit(id)}</p>\n"]);
}

#[test]
fn a_comment_or_text_in_the_changed_lines_conflicts() {
    conflict_between(&["      {/* why */}\n", GUARDED], &[CHILD, HISTORY]);
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      {/* why */}\n", HISTORY]);
    conflict_between(&[EXPORT, GUARDED], &[CHILD, "      some text\n"]);
}

#[test]
fn a_neighbour_that_changed_too_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("<Close />", "<Close now />"),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_parent_whose_tag_changed_too_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("gap=\"sm\"", "gap=\"lg\""),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn an_expression_that_is_also_put_elsewhere_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(&[EXPORT, GUARDED].concat()).replace("  return (", "  const old = edit(id);\n  return ("),
        bar(&[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

/// The parameter list, its type and the body of one function.
fn load(names: &[&str], types: &[&str], body: &str) -> String {
    let lines = |of: &[&str]| of.iter().map(|l| format!("  {l}\n")).collect::<String>();
    format!(
        "export function load({{\n{}}}: {{\n{}}}) {{\n  return {body};\n}}\n",
        lines(names),
        lines(types)
    )
}

#[test]
fn a_removed_parameter_name_that_the_other_side_edits_or_uses_conflicts() {
    let base = load(
        &["url,", "fail,"],
        &["url: string;", "fail: () => void;"],
        "get(url, fail)",
    );
    let ours = load(&["url,"], &["url: string;"], "get(url)");
    for theirs in [
        // The removed name's type is edited.
        load(
            &["url,", "fail,"],
            &["url: string;", "fail: (e: Error) => void;"],
            "get(url, fail)",
        ),
        // The removed name is used once more.
        load(
            &["url,", "sort,", "fail,"],
            &["url: string;", "sort: string;", "fail: () => void;"],
            "get(url, fail) || fail()",
        ),
    ] {
        assert_conflict(TS, [&base, &ours, &theirs]);
    }
}

#[test]
fn an_argument_removed_next_to_an_added_one_conflicts() {
    let f = |args: &[&str]| {
        let args: String = args.iter().map(|a| format!("    {a},\n")).collect();
        format!("export function f() {{\n  return g(\n{args}  );\n}}\n")
    };
    let [b, o, t] = [f(&["a", "b", "c"]), f(&["a", "c"]), f(&["a", "b", "n", "c"])];
    assert_conflict(TS, [&b, &o, &t]);
}

const KEYS: &str = "export const ONE = 'one';\nexport const TWO = 'two';\nexport const SIX = 'six';\nexport const TEN = 'ten';\n";

#[test]
fn constants_removed_next_to_an_added_one_merge() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    let theirs = KEYS.replace(
        "export const TEN",
        "export const NEW = 'new';\nexport const TEN",
    );
    let want = ours.replace(
        "export const TEN",
        "export const NEW = 'new';\nexport const TEN",
    );
    assert_clean(TS, [KEYS, ours, &theirs], &want);
}

#[test]
fn a_removed_constant_that_the_other_side_edits_conflicts() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    assert_conflict(TS, [KEYS, ours, &KEYS.replace("'two'", "'2'")]);
}

#[test]
fn a_removed_constant_that_the_other_side_starts_to_use_conflicts() {
    let ours = "export const ONE = 'one';\nexport const TEN = 'ten';\n";
    let theirs = format!("{KEYS}\nexport function f() {{\n  return TWO;\n}}\n");
    assert_conflict(TS, [KEYS, ours, &theirs]);
}

#[test]
fn a_python_import_removed_where_the_other_side_starts_to_use_it_conflicts() {
    let file = |names: &str, body: &str| {
        format!("from calc import (\n{names})\n\n\ndef test_sum():\n    assert {body}\n")
    };
    let base = file("    area,\n    total,\n    width,\n", "total(1) == area(1)");
    let ours = file("    area,\n    width,\n", "area(1) == 1");
    let theirs = format!(
        "{}\n\ndef test_more():\n    assert total(2) == 2\n",
        file("    area,\n    depth,\n    total,\n    width,\n", "total(1) == area(1)")
    );
    assert_conflict(&["a.py"], [&base, &ours, &theirs]);
}
