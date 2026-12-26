//! New duplicate keys in a JSON config file: one side adds another copy of a
//! key and the other side leaves that key alone. All copies stay as the first
//! side has them and the other keys merge. Anything else stays a conflict.

use std::path::Path;
use std::process::Command;

use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{merge, merge_config, merge_lock};
use yonk_core::structured::Structured;
use yonk_core::{MergeOptions, MergeOutcome};

const D1: &str = "\"d\": 1";
const D2: &str = "\"d\": 2";
const S: &str = "\"s\": 0";
const PLAN: &str = "\"plan\": \"Plan\"";
const REPORT: &str = "\"report\": \"Report\"";
const END: &str = "\"END\": \"end\"";

/// A document of `members` and then `END`, one per line, two-space indent.
fn doc(members: &[&str]) -> String {
    format!("{{\n  {}\n}}\n", [members, &[END]].concat().join(",\n  "))
}

/// The same with irregular blanks, which only the loose layout reads.
fn loose(members: &[&str]) -> String {
    let members = members.iter().map(|m| format!("    {m},\n"));
    format!("{{\n  \"odd\":0,\n{}  {END}\n}}\n", members.collect::<String>())
}

fn file_merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files_report(Path::new(path), base, ours, theirs, &opts)
        .expect("merges")
        .outcome
}

/// `adder` and `keeper` merge to `want` with `adder` as ours, and to
/// `swapped` with it as theirs.
fn assert_clean(name: &str, [base, adder, keeper]: [&str; 3], want: &str, swapped: &str) {
    for (o, t, want) in [(adder, keeper, want), (keeper, adder, swapped)] {
        let clean = Structured::Clean(want.to_owned());
        assert_eq!(merge_config(base, o, t), clean, "{name}");
        let clean = MergeOutcome::Clean(want.to_owned());
        assert_eq!(file_merge("en.json", base, o, t), clean, "{name}");
    }
}

/// No merge by key in either side order, and a conflict in the file. Both
/// sides also add a key before `END`, so the line merge conflicts too.
fn assert_refused(name: &str, base: &[&str], ours: &[&str], theirs: &[&str]) {
    for layout in [doc, loose] {
        let b = layout(base);
        let o = layout(&[ours, &[PLAN]].concat());
        let t = layout(&[theirs, &[REPORT]].concat());
        for (o, t) in [(&o, &t), (&t, &o)] {
            assert_eq!(merge_config(&b, o, t), Structured::Unsupported, "{name}");
            let merged = file_merge("en.json", &b, o, t);
            assert!(merged.conflicts() > 0, "{name}: {}", merged.text());
        }
    }
}

/// Two old duplicates, then two second copies with another value, as in a
/// translation file; both sides add keys at one place.
#[test]
fn a_translation_file_with_new_second_copies_merges() {
    let (old, a, b) = (["\"x\": 1", "\"x\": 1"], "\"save\": 1", "\"open\": 1");
    let (a2, b2) = ("\"save\": \"Save\"", "\"open\": \"Open\"");
    let base = [old[0], a, b, old[1], S];
    let adder = [old[0], a, b, old[1], S, PLAN, a2, b2];
    let keeper = [old[0], a, b, old[1], S, REPORT];
    let want = [old[0], a, b, old[1], S, PLAN, a2, b2, REPORT];
    let swapped = [old[0], a, b, old[1], S, REPORT, PLAN, a2, b2];
    assert_clean(
        "translations",
        [&doc(&base), &doc(&adder), &doc(&keeper)],
        &doc(&want),
        &doc(&swapped),
    );
}

/// The rule covers the strict layout only: `json_untouched_lines.rs` pins an
/// added copy between irregular lines as refused.
#[test]
fn a_new_copy_in_the_loose_layout_is_refused() {
    let (b, o) = (loose(&[D1, S]), loose(&[D1, S, PLAN, D2]));
    let t = loose(&[D1, S, REPORT]);
    for (o, t) in [(&o, &t), (&t, &o)] {
        assert_eq!(merge_config(&b, o, t), Structured::Unsupported);
        assert!(file_merge("en.json", &b, o, t).conflicts() > 0);
    }
}

#[test]
fn new_copies_stay_as_the_side_that_added_them_has_them() {
    // (name, base, the side that adds copies), before the added keys.
    type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str]);
    let cases: [Case; 8] = [
        ("below the old copy", &[D1, S], &[D1, D2, S]),
        ("above the old copy", &[D1, S], &[D2, D1, S]),
        ("above, past a key", &[S, D1], &[D2, S, D1]),
        ("same value, below", &[D1, S], &[D1, S, D1]),
        ("same value, above", &[S, D1], &[D1, S, D1]),
        ("third copy", &[D1, D2, S], &[D1, D2, "\"d\": 3", S]),
        ("third copy, between", &[D1, D2, S], &[D1, "\"d\": 3", D2, S]),
        ("two new copies", &[D1, S], &[D2, D1, "\"d\": 3", S]),
    ];
    let z: &[&str] = &["\"z\": 0"];
    for (name, base, adder) in cases {
        assert_clean(
            name,
            [
                &doc(&[base, z].concat()),
                &doc(&[adder, z, &[PLAN]].concat()),
                &doc(&[base, z, &[REPORT]].concat()),
            ],
            &doc(&[adder, z, &[PLAN, REPORT]].concat()),
            &doc(&[adder, z, &[REPORT, PLAN]].concat()),
        );
    }
}

#[test]
fn nested_objects_and_edits_to_other_keys() {
    let nest = |members: &[&str]| {
        let inner = members.join(",\n    ");
        doc(&[&format!("\"o\": {{\n    {inner}\n  }}"), S])
    };
    let want = nest(&[D1, D2, "\"e\": 5"]);
    assert_clean(
        "nested",
        [
            &nest(&[D1, "\"e\": 0"]),
            &nest(&[D1, D2, "\"e\": 0"]),
            &nest(&[D1, "\"e\": 5"]),
        ],
        &want,
        &want,
    );
    let want = doc(&[D1, D2, "\"s\": 7"]);
    assert_clean(
        "edit of another key",
        [&doc(&[D1, S]), &doc(&[D1, D2, S]), &doc(&[D1, "\"s\": 7"])],
        &want,
        &want,
    );
    let want = doc(&[D1, D2]);
    assert_clean(
        "removal of another key",
        [&doc(&[D1, S]), &doc(&[D1, D2, S]), &doc(&[D1])],
        &want,
        &want,
    );
}

#[test]
fn the_other_side_edits_the_key() {
    assert_refused("edit", &[D1, S], &[D1, D2, S], &["\"d\": 3", S]);
    assert_refused("same edit", &[D1, S], &[D1, D2, S], &[D2, S]);
    let three = [D1, D2, "\"d\": 3", S];
    assert_refused("edit an old copy", &[D1, D2, S], &three, &[D1, "\"d\": 4", S]);
}

#[test]
fn the_other_side_removes_the_key() {
    assert_refused("remove", &[D1, S], &[D1, D2, S], &[S]);
    assert_refused("remove one", &[D1, D2, S], &[D1, D2, D2, S], &[D1, S]);
}

#[test]
fn the_other_side_moves_the_key() {
    assert_refused("move", &[D1, S], &[D1, D2, S], &[S, D1]);
}

#[test]
fn the_other_side_adds_a_copy_too() {
    assert_refused("other copy", &[D1, S], &[D1, D2, S], &[D1, "\"d\": 3", S]);
    assert_refused("same copy", &[D1, S], &[D1, D2, S], &[D1, D2, S]);
}

#[test]
fn both_sides_add_copies_of_different_keys() {
    let e = "\"e\": 1";
    let (ours, theirs) = ([D1, D2, e, S], [D1, e, "\"e\": 2", S]);
    assert_refused("different keys", &[D1, e, S], &ours, &theirs);
}

#[test]
fn two_spellings_of_one_key() {
    let esc = "\"\\u0064\": 2";
    assert_refused("new copy", &[D1, S], &[D1, esc, S], &[D1, S]);
    assert_refused("old copies", &[D1, esc, S], &[D1, esc, D2, S], &[D1, esc, S]);
    assert_refused("other side", &[D1, S], &[D1, D2, S], &[D1, esc, S]);
    assert_refused("respelled", &[D1, S], &[D1, D2, S], &["\"\\u0064\": 1", S]);
    // `a` is new on both sides, next to a new copy the rule allows.
    let ours = [D1, D2, S, "\"a\": 1"];
    assert_refused("across", &[D1, S], &ours, &[D1, S, "\"\\u0061\": 1"]);
}

#[test]
fn package_json_and_lockfiles_stay_conflicts() {
    let b = doc(&[D1, S]);
    let (o, t) = (doc(&[D1, D2, S, PLAN]), doc(&[D1, S, REPORT]));
    for (o, t) in [(&o, &t), (&t, &o)] {
        assert_eq!(merge(&b, o, t), Structured::Unsupported);
        assert_eq!(merge_lock(&b, o, t), Structured::Unsupported);
        for path in ["package.json", "package-lock.json", "npm-shrinkwrap.json"] {
            assert!(file_merge(path, &b, o, t).conflicts() > 0, "{path}");
        }
    }
}

#[test]
fn the_adding_side_changes_an_old_copy() {
    let three = "\"d\": 3";
    assert_refused("edits it", &[D1, S], &[D2, three, S], &[D1, S]);
    assert_refused("moves it", &[D1, S], &[D2, S, D1], &[D1, S]);
    assert_refused("drops one", &[D1, D2, S], &[D1, three, S], &[D1, D2, S]);
    let e = "\"e\": 1";
    let ours = [e, "\"e\": 2", S];
    assert_refused("drops all", &[D1, D2, e, S], &ours, &[D1, D2, e, S]);
}

#[test]
fn copies_base_cannot_explain() {
    assert_refused("a new key twice", &[S], &[D1, D2, S], &[S]);
    assert_refused("one each", &[S], &[S, D1, D2], &[S, D1]);
    let nested = "\"d\": {\n    \"x\": 1,\n    \"x\": 2\n  }";
    assert_refused("copies in the copy", &[D1, S], &[D1, nested, S], &[D1, S]);
}

#[test]
fn a_new_copy_in_an_array_item() {
    let list = |copies: &str| format!("\"l\": [\n    {{\n      {copies}\n    }}\n  ]");
    let (one, two) = (list(D1), list(&format!("{D1},\n      {D2}")));
    let b = doc(&[&one, S]);
    let (o, t) = (doc(&[&two, S, PLAN]), doc(&[&one, S, REPORT]));
    for (o, t) in [(&o, &t), (&t, &o)] {
        assert_eq!(merge_config(&b, o, t), Structured::Unsupported);
    }
}

/// `1.2` from one side and patch `4` from the other is a version nobody
/// wrote.
#[test]
fn a_new_copy_of_a_version_part() {
    let version = |parts: &str| format!("\"version\": {{\n    \"major\": 1,\n    {parts}\n  }}");
    let base = version("\"minor\": 1,\n    \"patch\": 3");
    let ours = version("\"minor\": 1,\n    \"minor\": 2,\n    \"patch\": 3");
    let theirs = version("\"minor\": 1,\n    \"patch\": 4");
    assert_refused("version part", &[&base, S], &[&ours, S], &[&theirs, S]);
}

/// Parts split between the sides elsewhere in the file: the caller's check
/// does not read a file with new copies, so the merge itself refuses.
#[test]
fn a_split_version_next_to_a_new_copy() {
    let v = |minor: u8, patch: u8| {
        format!("\"version\": {{\n    \"minor\": {minor},\n    \"patch\": {patch}\n  }}")
    };
    let (base, ours, theirs) = (v(1, 3), v(2, 3), v(1, 4));
    assert_refused("split", &[D1, &base], &[D1, D2, &ours], &[D1, &theirs]);
}

#[test]
fn a_clash_on_another_key_is_still_a_conflict() {
    let base = doc(&[D1, S]);
    let (ours, theirs) = (doc(&[D1, D2, "\"s\": 1"]), doc(&[D1, "\"s\": 2"]));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        assert_eq!(merge_config(&base, o, t), Structured::conflict_on("s"));
        assert!(file_merge("en.json", &base, o, t).conflicts() > 0);
    }
}

/// When both sides also add one key at different places, the new copy would
/// land above the old one and the wrong value would win.
#[test]
fn copies_that_would_change_order_are_refused() {
    let n = "\"n\": 0";
    let base = doc(&[D1, S]);
    let (ours, theirs) = (doc(&[n, D1, S]), doc(&[D1, n, D2, S]));
    assert_eq!(merge_config(&base, &ours, &theirs), Structured::Unsupported);
}

/// Merges for `stderr_names_each_key_once`, which runs this test alone.
#[test]
fn stderr_probe() {
    let e = "\"e\": 1";
    let base = doc(&[D1, S, e]);
    let ours = doc(&[D1, D2, "\"d\": 3", S, e]);
    eprintln!("<clean>");
    let clean = merge_config(&base, &ours, &doc(&[D1, S, "\"e\": 2"]));
    eprintln!("<refused>");
    let refused = merge_config(&base, &ours, &doc(&["\"d\": 9", S, e]));
    let clash = merge_config(
        &doc(&[D1, S]),
        &doc(&[D1, D2, "\"s\": 1"]),
        &doc(&[D1, "\"s\": 2"]),
    );
    eprintln!("<end>");
    assert!(matches!(clean, Structured::Clean(_)));
    assert_eq!(refused, Structured::Unsupported);
    assert_eq!(clash, Structured::conflict_on("s"));
}

#[test]
fn stderr_names_each_key_once() {
    let out = Command::new(std::env::current_exe().expect("test program"))
        .args(["--exact", "--nocapture"])
        .arg("json_new_duplicate_key::stderr_probe")
        .output()
        .expect("runs");
    assert!(out.status.success());
    let err = String::from_utf8(out.stderr).expect("UTF-8");
    let line = "yonk: JSON key `d` is there more than once: one side added another copy, \
                and parsers keep only the last";
    let want = format!("<clean>\n{line}\n<refused>\n<end>\n");
    assert!(err.contains(&want), "{err}");
}
