//! The final newline of a JSON file merges three ways, like a value: the side
//! that adds or removes it wins (mlflow `b99b44f4af51`, `en.json`, where only
//! theirs added it and the merge dropped it).

use std::path::Path;

use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{merge, merge_config, merge_lock};
use yonk_core::structured::Structured;
use yonk_core::{MergeOptions, MergeOutcome};

type Driver = fn(&str, &str, &str) -> Structured;

const DRIVERS: [(&str, Driver); 3] = [
    ("merge", merge),
    ("merge_config", merge_config),
    ("merge_lock", merge_lock),
];

/// A three-member document that ends in `end` (`""` or `"\n"`).
fn doc(a: u32, c: u32, end: &str) -> String {
    format!("{{\n  \"a\": {a},\n  \"b\": 1,\n  \"c\": {c}\n}}{end}")
}

fn file_merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
    .outcome
}

/// Clean as `want` with every driver, in both side orders.
fn assert_clean(name: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    for (driver_name, driver) in DRIVERS {
        for (order, o, t) in [("as given", ours, theirs), ("swapped", theirs, ours)] {
            assert_eq!(
                driver(base, o, t),
                Structured::Clean(want.to_owned()),
                "{driver_name}, {name}, {order}"
            );
        }
    }
}

#[test]
fn final_newline_merges_three_ways() {
    // Endings of (base, ours, theirs, want).
    let cases = [
        ("", "", "\n", "\n"),
        ("", "\n", "\n", "\n"),
        ("", "", "", ""),
        ("\n", "\n", "\n", "\n"),
        ("\n", "\n", "", ""),
        ("\n", "", "", ""),
    ];
    for (b, o, t, want) in cases {
        assert_clean(
            &format!("{b:?} {o:?} {t:?}"),
            &doc(1, 1, b),
            &doc(2, 1, o),
            &doc(1, 2, t),
            &doc(2, 2, want),
        );
    }
}

#[test]
fn newline_is_the_only_change_on_one_side() {
    assert_clean(
        "newline only",
        &doc(1, 1, ""),
        &doc(2, 1, ""),
        &doc(1, 1, "\n"),
        &doc(2, 1, "\n"),
    );
}

#[test]
fn whole_file_merge_keeps_the_added_newline() {
    for path in ["en.json", "package.json", "package-lock.json"] {
        for end in ["\n", ""] {
            let (base, ours, theirs) = (doc(1, 1, ""), doc(2, 1, ""), doc(1, 2, end));
            for (order, o, t) in [("as given", &ours, &theirs), ("swapped", &theirs, &ours)] {
                assert_eq!(
                    file_merge(path, &base, o, t),
                    MergeOutcome::Clean(doc(2, 2, end)),
                    "{path}, theirs ends in {end:?}, {order}"
                );
            }
        }
    }
}

#[test]
fn a_real_clash_still_conflicts() {
    let (base, ours, theirs) = (doc(1, 1, ""), doc(2, 1, ""), doc(3, 1, "\n"));
    for (name, driver) in DRIVERS {
        for (order, o, t) in [("as given", &ours, &theirs), ("swapped", &theirs, &ours)] {
            assert!(driver(&base, o, t).is_conflict(), "{name}, {order}");
        }
    }
}
