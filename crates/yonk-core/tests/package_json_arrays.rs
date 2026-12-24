//! An array of `package.json` both sides changed merges as git merges its
//! lines, as long as every element of the result is accounted for by base,
//! ours and theirs. Anything else stays a conflict.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{merge_config, merge_lock};
use yonk_core::structured::Structured;
use yonk_core::{MergeOptions, MergeOutcome};

/// One menu entry: `command`, `when`, `group`.
type Item = [String; 3];

fn item(name: &str) -> Item {
    [
        format!("pr.{name}"),
        format!("view == {name}"),
        format!("inline@{name}"),
    ]
}

fn items(names: &[&str]) -> Vec<Item> {
    names.iter().map(|n| item(n)).collect()
}

/// Ten entries, each with its own text.
fn ten() -> Vec<Item> {
    (1..=10).map(|n| item(&n.to_string())).collect()
}

/// `list` with field `field` of the entries at `at` (from 1) edited.
fn edited(mut list: Vec<Item>, at: impl IntoIterator<Item = usize>, field: usize) -> Vec<Item> {
    for n in at {
        list[n - 1][field].push_str(" edited");
    }
    list
}

/// A `package.json` with `list` under `contributes.menus["view/title"]` and
/// one dependency.
fn doc_with(list: &[Item], dep: &str) -> String {
    let list: Vec<String> = list
        .iter()
        .map(|[command, when, group]| {
            format!(
                "        {{\n          \"command\": \"{command}\",\n          \"when\": \"{when}\",\n          \"group\": \"{group}\"\n        }}"
            )
        })
        .collect();
    format!(
        "{{\n  \"name\": \"ext\",\n  \"contributes\": {{\n    \"menus\": {{\n      \"view/title\": [\n{}\n      ]\n    }}\n  }},\n  \"dependencies\": {{\n    \"a\": \"{dep}\"\n  }}\n}}\n",
        list.join(",\n")
    )
}

fn doc(list: &[Item]) -> String {
    doc_with(list, "^1.0.0")
}

fn yonk(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new("package.json"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
    .outcome
}

/// `git merge-file`'s result, `None` when it conflicts.
fn git(base: &str, ours: &str, theirs: &str) -> Option<String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "yonk-package-json-arrays-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&dir).unwrap();
    for (name, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        fs::write(dir.join(name), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    match output.status.code() {
        Some(0) => Some(String::from_utf8(output.stdout).unwrap()),
        Some(1..=127) => None,
        _ => panic!("git merge-file failed: {output:?}"),
    }
}

fn is_conflict(outcome: &MergeOutcome) -> bool {
    matches!(outcome, MergeOutcome::Conflict { .. })
}

#[test]
fn separate_elements_merge_as_git_does() {
    let base = ten();
    let ours = edited(ten(), 1..=6, 1);
    let mut inserted = ten();
    inserted.splice(8..8, items(&["n1", "n2", "n3", "n4"]));
    let mut both_inserted = ours.clone();
    both_inserted.splice(8..8, items(&["n1", "n2", "n3", "n4"]));
    let cases = [
        (
            "edits 9 and 10",
            edited(ten(), 9..=10, 1),
            edited(ours.clone(), 9..=10, 1),
        ),
        ("inserts four before 9", inserted, both_inserted),
    ];
    for (name, theirs, want) in cases {
        let (b, o, t, want) = (doc(&base), doc(&ours), doc(&theirs), doc(&want));
        for (o, t) in [(&o, &t), (&t, &o)] {
            assert_eq!(git(&b, o, t).as_ref(), Some(&want), "{name}: git");
            assert_eq!(
                yonk(&b, o, t),
                MergeOutcome::Clean(want.clone()),
                "{name}: yonk"
            );
        }
    }
}

#[test]
fn two_edits_to_one_element_conflict() {
    let base = doc(&ten());
    let ours = doc(&edited(ten(), [5], 0));
    let theirs = doc(&edited(ten(), [5], 2));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert!(git(&base, o, t).is_some(), "git mixes the two edits");
        assert!(is_conflict(&yonk(&base, o, t)));
    }
}

#[test]
fn no_element_is_lost_or_repeated() {
    let abc = ["1", "2", "3", "4", "5", "6"];
    // Entries that differ in `command` only, so a diff can slide between them.
    let alike = |names: &[&str]| -> Vec<Item> {
        names
            .iter()
            .map(|n| [format!("pr.{n}"), "always".into(), "inline".into()])
            .collect()
    };
    let twins = items(&["x", "1", "2", "3", "x"]);
    // (name, base, ours, theirs)
    let cases = [
        (
            "same element added at both ends",
            items(&abc),
            items(&["n", "1", "2", "3", "4", "5", "6"]),
            items(&["1", "2", "3", "4", "5", "n", "6"]),
        ),
        (
            "one element moved two ways",
            items(&abc),
            items(&["3", "1", "2", "4", "5", "6"]),
            items(&["1", "2", "4", "5", "3", "6"]),
        ),
        (
            "lookalikes: one deleted, that one edited",
            alike(&abc),
            alike(&["1", "2", "4", "5", "6"]),
            edited(alike(&abc), [3], 2),
        ),
        (
            "each side edits another copy of one element",
            twins.clone(),
            edited(twins.clone(), [1], 0),
            edited(twins, [5], 0),
        ),
    ];
    for (name, base, ours, theirs) in cases {
        let (b, o, t) = (doc(&base), doc(&ours), doc(&theirs));
        for (o, t) in [(&o, &t), (&t, &o)] {
            let got = yonk(&b, o, t);
            assert!(is_conflict(&got), "{name}: {got:?}");
        }
    }
    // A lookalike deleted and its neighbour edited: both changes are kept.
    let base = doc(&alike(&abc));
    let ours = doc(&alike(&["1", "2", "4", "5", "6"]));
    let theirs = doc(&edited(alike(&abc), [2], 2));
    let want = doc(&edited(alike(&["1", "2", "4", "5", "6"]), [2], 2));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(yonk(&base, o, t), MergeOutcome::Clean(want.clone()));
    }
}

/// Every pair of one-element edits, deletions and insertions on lookalike
/// entries: a clean result holds exactly the elements the two sides ask for.
#[test]
fn clean_results_hold_exactly_the_expected_elements() {
    let n = 5;
    let base: Vec<Item> = (1..=n)
        .map(|i| [format!("pr.{i}"), "always".into(), "inline".into()])
        .collect();
    // (element touched, or none for an insertion; the new list)
    let changes = |side: &str| -> Vec<(Option<usize>, Vec<Item>)> {
        let mut all = Vec::new();
        for i in 0..n {
            for field in 0..3 {
                let mut list = base.clone();
                list[i][field].push_str(side);
                all.push((Some(i), list));
            }
            let mut list = base.clone();
            list.remove(i);
            all.push((Some(i), list));
            let mut list = base.clone();
            list.insert(i, [format!("pr.{side}"), "always".into(), "inline".into()]);
            all.push((None, list));
        }
        all
    };
    let mut clean = 0;
    for (oi, ours) in changes("ours") {
        for (ti, theirs) in changes("theirs") {
            // The same deletion on both sides is not a clash.
            if ours == theirs {
                continue;
            }
            let MergeOutcome::Clean(text) = yonk(&doc(&base), &doc(&ours), &doc(&theirs)) else {
                continue;
            };
            clean += 1;
            assert!(oi.is_none() || oi != ti, "both changed {oi:?}: {text}");
            // Untouched base elements, then what each side brought.
            let mut want: Vec<Item> = base
                .iter()
                .filter(|i| ours.contains(i) && theirs.contains(i))
                .cloned()
                .collect();
            for side in [&ours, &theirs] {
                want.extend(side.iter().filter(|i| !base.contains(i)).cloned());
            }
            want.sort();
            let json: Value = serde_json::from_str(&text).unwrap();
            let mut got: Vec<Item> = json["contributes"]["menus"]["view/title"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| ["command", "when", "group"].map(|k| v[k].as_str().unwrap().to_owned()))
                .collect();
            got.sort();
            assert_eq!(got, want, "{ours:?} {theirs:?}");
        }
    }
    assert!(clean > 100, "only {clean} clean merges");
}

#[test]
fn line_conflict_in_an_array_stays() {
    let add = |name: &str| {
        let mut list = ten();
        list.push(item(name));
        doc(&list)
    };
    let (base, ours, theirs) = (doc(&ten()), add("ours"), add("theirs"));
    assert_eq!(git(&base, &ours, &theirs), None);
    assert!(is_conflict(&yonk(&base, &ours, &theirs)));
}

#[test]
fn version_bumps_still_take_the_higher() {
    let base = doc(&ten());
    let ours = doc_with(&edited(ten(), [1], 1), "^1.2.0");
    let theirs = doc_with(&edited(ten(), [9], 1), "^1.1.0");
    let want = doc_with(&edited(ten(), [1, 9], 1), "^1.2.0");
    assert_eq!(
        yonk(&base, &ours, &theirs),
        MergeOutcome::Clean(want.clone())
    );
    assert_eq!(yonk(&base, &theirs, &ours), MergeOutcome::Clean(want));
}

#[test]
fn config_and_lock_rules_are_unchanged() {
    let base = doc(&ten());
    // Config files take both edits to one element, as git does.
    let ours = doc(&edited(ten(), [5], 0));
    let theirs = doc(&edited(ten(), [5], 2));
    let both = doc(&edited(edited(ten(), [5], 0), [5], 2));
    assert_eq!(merge_config(&base, &ours, &theirs), Structured::Clean(both));
    // Lockfile arrays stay atomic.
    let theirs = doc(&edited(ten(), [9], 1));
    assert!(merge_lock(&base, &ours, &theirs).is_conflict());
}
