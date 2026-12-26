//! Both sides add an object with one `name` but different content at two
//! places of one list of named objects (bead yonk-cw5k9.53). Git's line merge
//! is clean and has two entries of one name; here it is a conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const TS: &[&str] = &["a.ts", "a.tsx"];
const JS: &[&str] = &["a.js"];
const ECMA: &[&str] = &["a.ts", "a.tsx", "a.js"];

/// Merge in both side orders, for each path, with the default diff and with
/// the merge driver's (histogram).
fn each_way(
    paths: &[&str],
    [base, ours, theirs]: [&str; 3],
    mut check: impl FnMut(&str, MergeOutcome),
) {
    for path in paths {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, o, t) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let got = merge_files(Path::new(path), base, o, t, &opts);
                let how = format!("{path}, {order}, {diff:?}");
                check(&how, got.expect("merge never errors"));
            }
        }
    }
}

/// `want` is the result in both side orders: the edits are far apart.
fn assert_clean(paths: &[&str], texts: [&str; 3], want: &str) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

/// A conflict that shows both new entries, `/1` and `/2`.
fn assert_conflict(paths: &[&str], texts: [&str; 3]) {
    each_way(paths, texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{how} merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, .. } => {
            for url in ["'/1'", "'/2'"] {
                assert!(merged.contains(url), "{how} lost {url}:\n{merged}");
            }
        }
    });
}

/// An entry whose `name` is the expression `name`.
fn entry(name: &str, url: &str) -> String {
    format!("    {{\n      name: {name},\n      url: '{url}',\n    }},\n")
}

/// The entries `a` to `f`.
fn six() -> Vec<String> {
    let names = ["a", "b", "c", "d", "e", "f"];
    names
        .map(|n| entry(&format!("'{n}'"), &format!("/{n}")))
        .to_vec()
}

/// `items` with `new` after the entry at `after`.
fn with(items: &[String], after: usize, new: &str) -> Vec<String> {
    let mut items = items.to_vec();
    items.insert(after + 1, new.to_owned());
    items
}

fn nav(items: &[String]) -> String {
    format!(
        "export const nav = {{\n  title: 'x',\n  items: [\n{}  ],\n}};\n",
        items.concat()
    )
}

fn flat(items: &[String]) -> String {
    format!("export const nav = [\n{}];\n", items.concat())
}

type File = fn(&[String]) -> String;

/// Base, `one` added after `a`, `two` added after `e`, and both added.
fn versions(file: File, base: &[String], one: &str, two: &str) -> [String; 4] {
    let ours = with(base, 0, one);
    let theirs = with(base, base.len() - 2, two);
    let both = with(&with(base, base.len() - 2, two), 0, one);
    [base, &ours, &theirs, &both].map(file)
}

fn conflicts(paths: &[&str], file: File, base: &[String], one: &str, two: &str) {
    let [b, o, t, _] = versions(file, base, one, two);
    assert_conflict(paths, [&b, &o, &t]);
}

fn stays_clean(base: &[String], one: &str, two: &str) {
    let [b, o, t, both] = versions(nav, base, one, two);
    assert_clean(ECMA, [&b, &o, &t], &both);
}

#[test]
fn one_name_with_two_urls_conflicts_in_typescript() {
    conflicts(TS, nav, &six(), &entry("'new'", "/1"), &entry("'new'", "/2"));
}

#[test]
fn one_name_with_two_urls_conflicts_in_javascript() {
    conflicts(JS, nav, &six(), &entry("'new'", "/1"), &entry("'new'", "/2"));
}

#[test]
fn a_top_level_list_and_other_constants_conflict_too() {
    let files: [File; 3] = [
        flat,
        |items| nav(items).replace("export const nav =", "export default"),
        |items| {
            nav(items)
                .replace("nav = {", "nav = defineNav({")
                .replace("\n};", "\n});")
        },
    ];
    for file in files {
        conflicts(ECMA, file, &six(), &entry("'new'", "/1"), &entry("'new'", "/2"));
    }
}

#[test]
fn a_deeper_list_conflicts_when_a_section_is_added_above() {
    let file = |above: &str, items: &[String]| {
        format!(
            "export const nav = {{\n  sections: [\n{above}    {{\n      name: 'main',\n      items: [\n{}      ],\n    }},\n  ],\n}};\n",
            items.concat()
        )
    };
    let base = six();
    let above = "    {\n      name: 'top',\n      items: [\n        { name: 'home', url: '/' },\n      ],\n    },\n";
    let ours = with(&base, 0, &entry("'new'", "/1"));
    let theirs = with(&base, 4, &entry("'new'", "/2"));
    assert_conflict(
        ECMA,
        [&file("", &base), &file(above, &ours), &file("", &theirs)],
    );
}

#[test]
fn a_comment_or_a_spread_in_the_list_does_not_hide_the_repeat() {
    for other in ["    // more to come\n", "    ...shared,\n"] {
        let base = with(&six(), 2, other);
        conflicts(ECMA, nav, &base, &entry("'new'", "/1"), &entry("'new'", "/2"));
    }
}

#[test]
fn names_are_compared_by_value() {
    // The last two may be `new` at run time.
    for name in ["\"new\"", "`new`", "`${x}`", "'n\\u0065w'"] {
        conflicts(ECMA, nav, &six(), &entry("'new'", "/1"), &entry(name, "/2"));
    }
}

#[test]
fn a_rename_to_the_name_the_other_side_adds_conflicts() {
    let base = six();
    let mut ours = base.clone();
    ours[0] = entry("'new'", "/1");
    let theirs = with(&base, 4, &entry("'new'", "/2"));
    assert_conflict(ECMA, [&nav(&base), &nav(&ours), &nav(&theirs)]);
}

#[test]
fn different_names_stay_clean() {
    stays_clean(&six(), &entry("'one'", "/1"), &entry("'two'", "/2"));
}

#[test]
fn the_same_entry_on_both_sides_keeps_its_result() {
    stays_clean(&six(), &entry("'new'", "/1"), &entry("'new'", "/1"));
}

#[test]
fn a_spread_or_a_call_against_an_object_stays_clean() {
    for other in ["    ...more,\n", "    make('z'),\n"] {
        stays_clean(&six(), other, &entry("'z'", "/2"));
        stays_clean(&six(), &entry("'z'", "/1"), other);
    }
}

#[test]
fn a_list_that_already_repeats_a_name_stays_clean() {
    // Base repeats `c`.
    let base = with(&six(), 2, &entry("'c'", "/c2"));
    stays_clean(&base, &entry("'new'", "/1"), &entry("'new'", "/2"));
    // One side brings two `new` itself.
    let two = [entry("'new'", "/1"), entry("'new'", "/3")].concat();
    stays_clean(&six(), &two, &entry("'new'", "/2"));
}

#[test]
fn one_name_in_two_lists_stays_clean() {
    let file = |left: &[String], right: &[String]| {
        format!(
            "export const nav = {{\n  left: [\n{}  ],\n  right: [\n{}  ],\n}};\n",
            left.concat(),
            right.concat()
        )
    };
    let left = six();
    let right = ["g", "h", "i"].map(|n| entry(&format!("'{n}'"), &format!("/{n}")));
    let left_new = with(&left, 0, &entry("'new'", "/1"));
    let right_new = with(&right, 1, &entry("'new'", "/2"));
    assert_clean(
        ECMA,
        [
            &file(&left, &right),
            &file(&left_new, &right),
            &file(&left, &right_new),
        ],
        &file(&left_new, &right_new),
    );
}

#[test]
fn two_fields_of_one_entry_edited_far_apart_stay_clean() {
    let long = |url: &str, last: &str| {
        let mid: String = (0..8).map(|n| format!("      f{n}: {n},\n")).collect();
        format!("    {{\n      name: 'long',\n      url: '{url}',\n{mid}      last: '{last}',\n    }},\n")
    };
    let file = |item: &str| nav(&with(&six(), 2, item));
    assert_clean(
        ECMA,
        [
            &file(&long("/0", "x")),
            &file(&long("/1", "x")),
            &file(&long("/0", "y")),
        ],
        &file(&long("/1", "y")),
    );
}
