//! Names each side added inside a one-line Python list (bead yonk-cw5k9.41):
//! all are kept, and what must stay a conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.py"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge with the default diff and with the merge driver's (histogram).
fn each_diff(texts: [&str; 3], check: impl Fn(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        check(&format!("{diff:?}"), merge(texts, diff));
    }
}

fn assert_merges(texts: [&str; 3], want: &str) {
    each_diff(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

/// `wants`: the result, and the one with the sides swapped.
fn assert_clean([base, ours, theirs]: [&str; 3], wants: [&str; 2]) {
    assert_merges([base, ours, theirs], wants[0]);
    assert_merges([base, theirs, ours], wants[1]);
}

fn assert_conflict([base, ours, theirs]: [&str; 3]) {
    for texts in [[base, ours, theirs], [base, theirs, ours]] {
        each_diff(texts, |how, got| {
            if let MergeOutcome::Clean(text) = got {
                panic!("{how} merges clean:\n{text}");
            }
        });
    }
}

/// A module with the statement `list` and a function that uses `KINDS`.
fn file(list: &str) -> String {
    format!(
        "\"\"\"Paint.\"\"\"\n\nfrom shop import Kind\n\nLIMIT = 4\n\n{list}\n\n\ndef stock(shelf):\n    return shelf.load(KINDS)\n"
    )
}

/// The statement with these items, `R B` for `[Kind.R, Kind.B]`.
fn kinds(items: &str) -> String {
    let items: Vec<String> = items
        .split(' ')
        .map(|name| match name.strip_prefix('=') {
            Some(as_is) => as_is.to_owned(),
            None => format!("Kind.{name}"),
        })
        .collect();
    format!("KINDS = [{}]", items.join(", "))
}

/// Merge lists written for [`kinds`].
fn clean(lists: [&str; 3], wants: [&str; 2]) {
    let [b, o, t] = lists.map(|l| file(&kinds(l)));
    let wants = wants.map(|l| file(&kinds(l)));
    assert_clean([&b, &o, &t], [&wants[0], &wants[1]]);
}

fn conflict(lists: [&str; 3]) {
    let [b, o, t] = lists.map(|l| file(&kinds(l)));
    assert_conflict([&b, &o, &t]);
}

/// Merge `R B`, `R G B` and `R W B` in a file `render` makes of the statement.
fn conflict_in(render: impl Fn(&str) -> String) {
    let [b, o, t] = ["R B", "R G B", "R W B"].map(|l| render(&kinds(l)));
    assert_conflict([&b, &o, &t]);
}

#[test]
fn names_added_at_one_place_are_both_kept_ours_first() {
    clean(["R B", "R G B", "R W B"], ["R G W B", "R W G B"]);
    clean(["R B", "G R B", "W R B"], ["G W R B", "W G R B"]);
}

#[test]
fn names_added_at_different_places_are_both_kept() {
    clean(["R B X", "R G B X", "R B W X"], ["R G B W X"; 2]);
    clean(["R B", "R G B", "R B W"], ["R G B W"; 2]);
}

#[test]
fn two_names_of_one_side_stay_in_order() {
    clean(["R B", "R G H B", "R W B"], ["R G H W B", "R W G H B"]);
    clean(["R B", "G R H B", "R W B"], ["G R H W B", "G R W H B"]);
}

#[test]
fn an_annotation_and_a_trailing_comma_are_kept() {
    for (from, to) in [("KINDS =", "KINDS: list[Kind] ="), ("]", ",]")] {
        let [b, o, t, x, y] = ["R B", "R G B", "R W B", "R G W B", "R W G B"]
            .map(|l| file(&kinds(l).replacen(from, to, 1)));
        assert_clean([&b, &o, &t], [&x, &y]);
    }
}

/// The shape of the real file: an annotated list that two functions pass on.
#[test]
fn a_list_passed_to_two_functions_is_merged() {
    let shop = |items| {
        let list = kinds(items).replacen("KINDS =", "KINDS: list[Kind] =", 1);
        file(&list) + "\n\ndef clear(shelf):\n    return shelf.unload(shelf.key, KINDS)\n"
    };
    let lf = ["R B", "R G B", "R W B", "R G W B", "R W G B"].map(shop);
    let crlf = lf.clone().map(|text| text.replace('\n', "\r\n"));
    for [b, o, t, x, y] in [lf, crlf] {
        assert_clean([&b, &o, &t], [&x, &y]);
    }
}

#[test]
fn another_edit_elsewhere_does_not_matter() {
    let [b, o, t, x, y] =
        ["R B", "R G B", "R W B", "R G W B", "R W G B"].map(|l| file(&kinds(l)));
    let edit = |s: &str| s.replace("LIMIT = 4", "LIMIT = 5");
    assert_clean([&b, &edit(&o), &t], [&edit(&x), &edit(&y)]);
}

#[test]
fn a_removed_name_conflicts() {
    conflict(["R B", "R G", "R W B"]);
    conflict(["R B X", "R G X", "R B W X"]);
}

#[test]
fn a_moved_name_conflicts() {
    conflict(["R B", "B G R", "R W B"]);
    conflict(["R B X", "B R G X", "R W B X"]);
}

#[test]
fn an_item_that_is_a_call_conflicts() {
    conflict(["R B", "R =Kind.of(1) B", "R W B"]);
    conflict(["R =make().x B", "R G =make().x B", "R W =make().x B"]);
}

#[test]
fn a_spread_conflicts() {
    conflict(["R B", "R =*Kind.ALL B", "R W B"]);
    conflict(["R =*MORE", "R G =*MORE", "R W =*MORE"]);
}

#[test]
fn a_number_conflicts() {
    conflict(["R B", "R =1 B", "R W B"]);
    conflict(["R =1.5", "R G =1.5", "R W =1.5"]);
}

#[test]
fn a_string_conflicts() {
    conflict(["R B", "R =\"a.b\" B", "R W B"]);
    conflict(["R ='b'", "R G ='b'", "R W ='b'"]);
}

#[test]
fn a_name_without_a_dot_conflicts() {
    conflict(["R B", "R =GREEN B", "R W B"]);
}

#[test]
fn a_comment_conflicts() {
    conflict_in(|list| file(&format!("# What we sell.\n{list}")));
    conflict_in(|list| file(&format!("{list}  # sold")));
    let [b, o, t] = ["", " Kind.G,", " Kind.W,"]
        .map(|new| file(&format!("KINDS = [  # sold\n    Kind.R,{new} Kind.B,\n]")));
    assert_conflict([&b, &o, &t]);
}

#[test]
fn one_name_added_by_both_in_different_places_conflicts() {
    conflict(["R B", "G R B", "R G B"]);
    conflict(["R B X", "R G B X", "R B G W X"]);
}

#[test]
fn one_name_added_by_both_next_to_another_conflicts() {
    conflict(["R B", "R G B", "R G W B"]);
}

#[test]
fn one_name_under_two_paths_conflicts() {
    conflict(["R B", "R G B", "R =shop.Kind.G B"]);
    conflict(["R B", "R =shop.Kind.R B", "R W B"]);
}

#[test]
fn a_name_that_is_there_twice_conflicts() {
    conflict(["R B R", "R G B R", "R W B R"]);
    conflict(["R B", "R B B", "R W B"]);
}

#[test]
fn a_tuple_conflicts() {
    conflict_in(|list| file(&list.replace('[', "(").replace(']', ")")));
}

#[test]
fn a_list_in_a_class_conflicts() {
    conflict_in(|list| file(&format!("KINDS = 1\n\n\nclass Shop:\n    {list}")));
}

#[test]
fn a_length_both_sides_changed_conflicts() {
    let [b, o, t] = ["R B", "R G B", "R W B"].map(|l| file(&kinds(l)));
    let check = |s: &str, n| format!("{s}\n\ndef full():\n    return len(KINDS) == {n}\n");
    assert_conflict([&check(&b, 2), &check(&o, 3), &check(&t, 3)]);
}

/// Both sides changed the same number on a line that does not name the list.
#[test]
fn a_count_both_sides_changed_conflicts() {
    let count = |l, n| file(&kinds(l)) + &format!("\n\nCOUNT = {n}\n");
    let len = |l, n| {
        file(&kinds(l))
            + &format!("\n\ndef full():\n    return len(\n        KINDS\n    ) == {n}\n")
    };
    assert_conflict([&count("R B", 2), &count("R G B", 3), &count("R W B", 3)]);
    assert_conflict([&len("R B", 2), &len("R G B", 3), &len("R W B", 3)]);
}

/// Theirs may have dropped the star import that `Other` comes from.
#[test]
fn a_new_name_with_a_new_prefix_conflicts() {
    conflict(["R B", "R =Other.G B", "R W B"]);
    conflict(["R B", "R =shop.Kind.G B", "R W B"]);
}

#[test]
fn a_list_unpacked_into_arguments_conflicts() {
    conflict_with("    return x(*KINDS)\n");
    conflict_with("    return x(\n        *KINDS,\n    )\n");
}

#[test]
fn a_list_read_by_position_conflicts() {
    conflict_in(|list| file(list) + "\n\ndef second():\n    return KINDS[1]\n");
}

/// Merge as [`conflict_in`] does, with another function that has this `body`.
fn conflict_with(body: &str) {
    conflict_in(|list| file(list) + "\n\ndef more(x):\n" + body);
}

#[test]
fn a_list_searched_or_changed_by_position_conflicts() {
    conflict_with("    return KINDS.index(x)\n");
    conflict_with("    return KINDS.pop()\n");
    conflict_with("    KINDS.insert(1, x)\n");
}

#[test]
fn a_list_that_is_enumerated_conflicts() {
    conflict_with("    return [i for i, kind in enumerate(KINDS)]\n");
    conflict_with("    return dict(\n        enumerate(\n            KINDS,\n        )\n    )\n");
}

#[test]
fn a_list_that_is_unpacked_conflicts() {
    conflict_with("    a, b = KINDS\n    return a\n");
    conflict_with("    a, b = KINDS  # both\n    return a\n");
}

#[test]
fn a_list_that_is_zipped_conflicts() {
    conflict_with("    return dict(\n        zip(\n            KINDS,\n            x,\n        )\n    )\n");
}

#[test]
fn a_new_name_the_other_side_uses_elsewhere_conflicts() {
    let [b, o, t] = ["R B", "R G B", "R W B"].map(|l| file(&kinds(l)));
    let t = t.replace("LIMIT = 4\n", "LIMIT = 4\nLATE = [Kind.G]\n");
    assert_conflict([&b, &o, &t]);
}

#[test]
fn a_name_whose_definition_the_other_side_removed_conflicts() {
    let class = |g: &str| format!("class Kind:\n    R = 1\n{g}    B = 3\n    W = 4\n\n\n");
    let [b, o, t] = [
        class("    G = 2\n") + &kinds("R B") + "\n",
        class("    G = 2\n") + &kinds("R G B") + "\n",
        class("") + &kinds("R W B") + "\n",
    ];
    assert_conflict([&b, &o, &t]);
}
