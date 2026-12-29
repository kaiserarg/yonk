//! Both sides insert different objects at one place in a list of named
//! objects (bead yonk-cw5k9.39): what keeps both, and what must stay a
//! conflict.
//!
//! The rule is only asked when the line merge conflicts, so the inputs of the
//! conflict tests are ones that do: a one-line item or one that shares its
//! first lines with a neighbour can merge clean by lines, like in git.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const ECMA: &[&str] = &["a.ts", "a.tsx", "a.js"];
const TS: &[&str] = &["a.ts", "a.tsx"];

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram). `check` also gets whether the sides are
/// swapped.
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, bool, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for swapped in [false, true] {
                let (o, t) = if swapped {
                    (theirs, ours)
                } else {
                    (ours, theirs)
                };
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let got = merge_files(Path::new(path), base, o, t, &opts);
                let how = format!("{path}, swapped {swapped}, {diff:?}");
                check(&how, swapped, got.expect("merge never errors"));
            }
        }
    }
}

/// `want` is the result as is and with the sides swapped.
fn assert_clean(paths: &[&str], texts: [&str; 3], want: [&str; 2]) {
    each_way(paths, texts, |how, swapped, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want[usize::from(swapped)], "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, _, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// A list item with these lines, indented by `pad`.
fn item(pad: &str, lines: &[&str]) -> String {
    let body: String = lines.iter().map(|l| format!("{pad}  {l}\n")).collect();
    format!("{pad}{{\n{body}{pad}}},\n")
}

const DEEP: &str = "        ";

fn dish(name: &str) -> String {
    let (name, url) = (format!("name: '{name}',"), format!("url: '/menu/{name}',"));
    item(DEEP, &[&name, &url, "open: kitchenOpen,"])
}

/// A menu whose second section holds `items`.
fn menu(items: &[&str]) -> String {
    format!(
        "const kitchenOpen = true;\n\nexport const menu = {{\n  title: 'Menu',\n  sections: [\n    {{ name: 'Drinks', url: '/drinks' }},\n    {{\n      name: 'Dishes',\n      items: [\n{}      ],\n    }},\n  ],\n}};\n",
        items.concat()
    )
}

/// The same, as the top-level value.
fn flat(items: &[&str]) -> String {
    format!("export const dishes = [\n{}];\n", items.concat())
}

type File = fn(&[&str]) -> String;

/// `soup` and `cake`, with `ours` and `theirs` between them: a conflict.
fn conflict_between(paths: &[&str], ours: &[&str], theirs: &[&str]) {
    let (soup, cake) = (dish("soup"), dish("cake"));
    let around = |new: &[&str]| menu(&[&[soup.as_str()], new, &[cake.as_str()]].concat());
    assert_conflict(paths, [&around(&[]), &around(ours), &around(theirs)]);
}

/// The control for [`conflict_between`]: ordinary new items there merge.
fn clean_between(paths: &[&str], file: File, ours: &[&str], theirs: &[&str]) {
    let (soup, cake) = (dish("soup"), dish("cake"));
    let around = |new: &[&str]| file(&[&[soup.as_str()], new, &[cake.as_str()]].concat());
    assert_clean(
        paths,
        [&around(&[]), &around(ours), &around(theirs)],
        [
            &around(&[ours, theirs].concat()),
            &around(&[theirs, ours].concat()),
        ],
    );
}

#[test]
fn different_items_in_the_middle_are_both_kept() {
    let files: [File; 2] = [menu, flat];
    for file in files {
        clean_between(ECMA, file, &[&dish("pie")], &[&dish("stew")]);
    }
}

#[test]
fn two_items_against_one_are_all_kept() {
    clean_between(ECMA, menu, &[&dish("pie"), &dish("rice")], &[&dish("stew")]);
}

#[test]
fn items_at_the_start_and_the_end_of_a_nested_list_are_kept() {
    let (soup, pie, stew) = (&dish("soup"), &dish("pie"), &dish("stew"));
    assert_clean(
        ECMA,
        [&menu(&[soup]), &menu(&[pie, soup]), &menu(&[stew, soup])],
        [&menu(&[pie, stew, soup]), &menu(&[stew, pie, soup])],
    );
    assert_clean(
        ECMA,
        [&menu(&[soup]), &menu(&[soup, pie]), &menu(&[soup, stew])],
        [&menu(&[soup, pie, stew]), &menu(&[soup, stew, pie])],
    );
}

#[test]
fn a_cast_url_is_compared_without_its_type() {
    let cast = |name: &str| {
        let url = format!("url: '/menu/{name}' as `/${{string}}`,");
        item(DEEP, &[&format!("name: '{name}',"), &url])
    };
    clean_between(TS, menu, &[&cast("pie")], &[&cast("stew")]);
    let renamed = cast("pie").replace("name: 'pie'", "name: 'tart'");
    conflict_between(TS, &[&cast("pie")], &[&renamed]);
}

#[test]
fn lists_keyed_by_url_or_author_id_are_kept() {
    for row in [
        |n: u32| item("  ", &[&format!("url: '/people/{n}',"), "active: true,"]),
        |n: u32| item("  ", &[&format!("author_id: {n},"), "active: true,"]),
    ] {
        let [a, b, c, d] = [1, 2, 3, 4].map(row);
        assert_clean(
            ECMA,
            [&flat(&[&a, &b]), &flat(&[&a, &c, &b]), &flat(&[&a, &d, &b])],
            [&flat(&[&a, &c, &d, &b]), &flat(&[&a, &d, &c, &b])],
        );
    }
}

#[test]
fn crlf_files_keep_their_line_ends() {
    let crlf = |items: &[&str]| menu(items).replace('\n', "\r\n");
    clean_between(ECMA, crlf, &[&dish("pie")], &[&dish("stew")]);
}

#[test]
fn the_same_name_with_different_content_conflicts() {
    let other = dish("pie").replace("/menu/pie", "/menu/pies");
    conflict_between(ECMA, &[&dish("pie")], &[&other]);
}

#[test]
fn the_same_url_or_id_under_different_names_conflicts() {
    let same_url = dish("tart").replace("/menu/tart", "/menu/pie");
    conflict_between(ECMA, &[&dish("pie")], &[&same_url]);
    let with_id = |name| dish(name).replace("open:", "id: 7,\n          open:");
    conflict_between(ECMA, &[&with_id("pie")], &[&with_id("stew")]);
}

#[test]
fn the_same_name_in_other_quotes_conflicts() {
    let quoted = dish("pie")
        .replace("'pie'", "\"pie\"")
        .replace("/menu/pie", "/menu/pies");
    conflict_between(ECMA, &[&dish("pie")], &[&quoted]);
}

#[test]
fn a_name_the_list_already_has_conflicts() {
    let again = dish("cake").replace("/menu/cake", "/menu/soup");
    conflict_between(ECMA, &[&dish("pie"), &again], &[&dish("stew")]);
}

#[test]
fn a_removed_item_conflicts() {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    // Of another shape, so that the diff doesn't read its removal and the new
    // item as renames.
    let tea = &item(DEEP, &["name: 'tea',", "hot: true,", "sizes: ['s', 'l'],"]);
    let (base, theirs) = (menu(&[tea, soup, cake]), menu(&[tea, soup, stew, cake]));
    for ours in [menu(&[tea, soup, pie]), menu(&[soup, pie, cake])] {
        assert_conflict(ECMA, [&base, &ours, &theirs]);
    }
}

#[test]
fn a_moved_item_conflicts() {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    assert_conflict(
        ECMA,
        [
            &menu(&[soup, cake]),
            &menu(&[cake, pie, soup]),
            &menu(&[soup, stew, cake]),
        ],
    );
}

#[test]
fn an_edited_neighbour_conflicts() {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    let edited = &cake.replace("/menu/cake", "/menu/gateau");
    assert_conflict(
        ECMA,
        [
            &menu(&[soup, cake]),
            &menu(&[soup, pie, edited]),
            &menu(&[soup, stew, cake]),
        ],
    );
}

/// `extra` is in the list in all three versions.
fn conflict_beside(paths: &[&str], extra: &str) {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    assert_conflict(
        paths,
        [
            &menu(&[extra, soup, cake]),
            &menu(&[extra, soup, pie, cake]),
            &menu(&[extra, soup, stew, cake]),
        ],
    );
}

#[test]
fn a_spread_in_the_list_conflicts() {
    conflict_beside(ECMA, "        ...specials,\n");
    let new = [&dish("pie"), "        ...specials,\n"];
    conflict_between(ECMA, &new, &[&dish("stew")]);
}

#[test]
fn a_spread_in_an_item_conflicts() {
    let spread = item(DEEP, &["...defaults,", "name: 'pie',", "url: '/menu/pie',"]);
    conflict_beside(ECMA, &spread.replace("pie", "tea"));
    conflict_between(ECMA, &[&spread], &[&dish("stew")]);
}

#[test]
fn a_call_in_the_list_or_in_an_item_conflicts() {
    conflict_beside(ECMA, "        dish('tea'),\n");
    let new = [&dish("pie"), "        dish('rice'),\n"];
    conflict_between(ECMA, &new, &[&dish("stew")]);
    let called = dish("pie").replace("kitchenOpen", "isOpen()");
    conflict_between(ECMA, &[&called], &[&dish("stew")]);
}

#[test]
fn a_call_around_the_list_conflicts() {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    let sorted = |items: &[&str]| {
        menu(items)
            .replace("items: [", "items: sorted([")
            .replace("      ],\n", "      ]),\n")
    };
    assert_conflict(
        ECMA,
        [
            &sorted(&[soup, cake]),
            &sorted(&[soup, pie, cake]),
            &sorted(&[soup, stew, cake]),
        ],
    );
}

#[test]
fn bare_strings_and_numbers_conflict() {
    for [a, b, c, d] in [["'a'", "'b'", "'c'", "'d'"], ["1", "2", "3", "4"]] {
        let [a, b, c, d] = &[a, b, c, d].map(|v| format!("{DEEP}{v},\n"));
        assert_conflict(
            ECMA,
            [&menu(&[a, b]), &menu(&[a, c, b]), &menu(&[a, d, b])],
        );
    }
}

#[test]
fn a_comment_in_the_list_or_in_an_item_conflicts() {
    conflict_beside(ECMA, "        // keep sorted\n");
    let noted = dish("pie").replace("open:", "// for now\n          open:");
    conflict_between(ECMA, &[&noted], &[&dish("stew")]);
}

#[test]
fn an_item_without_the_key_conflicts() {
    conflict_beside(ECMA, &item(DEEP, &["divider: true,"]));
    let nameless = item(DEEP, &["divider: true,"]);
    conflict_between(ECMA, &[&nameless], &[&dish("stew")]);
}

#[test]
fn a_name_that_is_no_plain_value_conflicts() {
    let computed = dish("pie").replace("'pie'", "kitchenOpen");
    conflict_between(ECMA, &[&computed], &[&dish("stew")]);
}

#[test]
fn a_base_list_that_repeats_its_names_conflicts() {
    let row = |n: u32| item(DEEP, &["name: 'soup',", &format!("size: {n},")]);
    let [a, b] = &[1, 2].map(row);
    let named = |name| item(DEEP, &[&format!("name: '{name}',"), "size: 3,"]);
    let [pie, stew] = &["pie", "stew"].map(named);
    assert_conflict(
        ECMA,
        [&menu(&[a, b]), &menu(&[a, pie, b]), &menu(&[a, stew, b])],
    );
}

#[test]
fn a_second_edit_in_the_unit_conflicts() {
    let [soup, pie, stew, cake] = &["soup", "pie", "stew", "cake"].map(dish);
    let ours = menu(&[soup, pie, cake]).replace("'Menu'", "'Our menu'");
    assert_conflict(
        ECMA,
        [&menu(&[soup, cake]), &ours, &menu(&[soup, stew, cake])],
    );
}

#[test]
fn a_new_item_that_uses_what_the_other_side_deleted_conflicts() {
    let row = |name: &str, open: &str| {
        let url = format!("url: '/menu/{name}',");
        item(DEEP, &[&format!("name: '{name}',"), &url, open])
    };
    let [soup, cake] = &["soup", "cake"].map(|n| row(n, "open: true,"));
    let (pie, stew) = (&row("pie", "open: kitchenOpen,"), &row("stew", "open: true,"));
    let theirs = menu(&[soup, stew, cake]).replace("const kitchenOpen = true;\n\n", "");
    assert_conflict(
        ECMA,
        [&menu(&[soup, cake]), &menu(&[soup, pie, cake]), &theirs],
    );
}
