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

/// `Bar` with the guard's name declared in the body, as `head` says.
fn with_head(head: &str, children: &str) -> String {
    bar(children)
        .replace("id, compact, edit", "id, edit")
        .replace("  return (", &format!("{head}  return ("))
}

const COMPACT: &str = "  const compact = useCompact();\n";

#[test]
fn a_guard_on_a_constant_the_other_side_keeps_merges() {
    let [b, o, t, want] = [
        with_head(COMPACT, CHILD),
        with_head(COMPACT, GUARDED),
        with_head(COMPACT, &[CHILD, HISTORY].concat()),
        with_head(COMPACT, &[GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

/// The side with the condition can declare its name itself.
#[test]
fn a_guard_on_a_constant_declared_with_it_merges() {
    let [b, o, t, want] = [
        with_head("", CHILD),
        with_head(COMPACT, GUARDED),
        with_head("", &[CHILD, HISTORY].concat()),
        with_head(COMPACT, &[GUARDED, HISTORY].concat()),
    ];
    assert_clean(JSX, [&b, &o, &t], &want);
}

#[test]
fn a_guard_on_a_constant_the_other_side_removes_renames_or_moves_conflicts() {
    let [b, o] = [CHILD, GUARDED].map(|c| with_head(COMPACT, c));
    for head in [
        "",
        "  const small = useCompact();\n",
        "  const {compact: small} = useCompact();\n",
        "  if (id) {\n    const compact = useCompact();\n    log(compact);\n  }\n",
    ] {
        let t = with_head(head, &[CHILD, HISTORY].concat());
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

#[test]
fn a_guard_on_a_var_the_other_side_removes_conflicts() {
    let head = "  if (id) {\n    var compact = useCompact();\n  }\n";
    let [b, o] = [CHILD, GUARDED].map(|c| with_head(head, c));
    let t = with_head("", &[CHILD, HISTORY].concat());
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_guard_on_a_parameter_the_other_side_removes_or_renames_conflicts() {
    let [b, o] = [bar(CHILD), bar(GUARDED)];
    for names in ["id, edit", "id, small, edit", "id, compact: small, edit"] {
        let t = bar(&[CHILD, HISTORY].concat()).replace("id, compact, edit", names);
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

/// The name still exists, but the other side made it mean something else.
#[test]
fn a_guard_on_a_name_the_other_side_declares_anew_conflicts() {
    let file = |head: &str, children: &str| {
        format!("const compact = true;\n\n{}", with_head(head, children))
    };
    let [b, o, t] = [
        file("", CHILD),
        file("", GUARDED),
        file(COMPACT, &[CHILD, HISTORY].concat()),
    ];
    assert_conflict(JSX, [&b, &o, &t]);
}

#[test]
fn a_guard_on_a_name_from_the_file_that_the_other_side_removes_conflicts() {
    for top in [
        "const compact = isCompact();\n\n",
        "import {compact} from './compact';\n\n",
    ] {
        let [b, o] = [CHILD, GUARDED].map(|c| format!("{top}{}", with_head("", c)));
        let t = with_head("", &[CHILD, HISTORY].concat());
        assert_conflict(JSX, [&b, &o, &t]);
    }
}

#[test]
fn a_guard_on_a_property_the_other_side_removes_conflicts() {
    let file = |ty: &str, children: &str| {
        bar(children).replace("{id, compact, edit}", &format!("{{id, props}}: {{{ty}}}"))
    };
    let [b, o, t] = [
        file("id: string; props: {compact: boolean}", CHILD),
        file(
            "id: string; props: {compact: boolean}",
            "      {!props.compact && edit(id)}\n",
        ),
        file("id: string; props: {}", &[CHILD, HISTORY].concat()),
    ];
    assert_conflict(&["a.tsx"], [&b, &o, &t]);
}

/// The same with the sides swapped: the new child uses what the side with the
/// condition removed.
#[test]
fn a_new_child_that_uses_a_name_the_other_side_removes_conflicts() {
    let head = "  const {user, compact} = useView();\n";
    let new = "      <History of={user} />\n";
    let [b, t] = [CHILD.to_owned(), [CHILD, new].concat()].map(|c| with_head(head, &c));
    for head in [
        "  const {compact} = useView();\n",
        "  const {user: owner, compact} = useView();\n",
    ] {
        assert_conflict(JSX, [&b, &with_head(head, GUARDED), &t]);
    }
}

#[test]
fn a_thing_both_sides_add_conflicts_when_one_is_under_a_condition() {
    for (ours, theirs) in [
        ("{exportButton(id)}", "{id && exportButton(id)}"),
        ("{exportButton(id)}", "{id ? exportButton(id, 1) : null}"),
        ("<Button>Export</Button>", "{id && <Button>Export</Button>}"),
        ("<Button>Export</Button>", "{id && (<Button>\n        Export\n      </Button>)}"),
        ("<Button>Export</Button>", "{id && <Button big>Export</Button>}"),
        ("<Export />", "{id && <Export />}"),
        ("<Export />", "{id && <Export></Export>}"),
        ("{label}", "{id && label}"),
    ] {
        for (a, b) in [(ours, theirs), (theirs, ours)] {
            let [a, b] = [a, b].map(|c| format!("      {c}\n"));
            conflict_between(&[&a, GUARDED], &[CHILD, &b]);
            conflict_between(&[GUARDED, &a], &[&b, CHILD]);
        }
    }
}

/// One side adds it next to the child, the other in another place.
#[test]
fn a_thing_both_sides_add_in_different_places_conflicts() {
    let [b, o, t] = [
        bar(CHILD),
        bar(GUARDED).replace("      <Star", "      <Button>Export</Button>\n      <Star"),
        bar(&[CHILD, "      {id && <Button>Export</Button>}\n"].concat()),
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
