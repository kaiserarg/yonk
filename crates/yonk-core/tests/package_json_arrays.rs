//! An array of `package.json` both sides changed merges as git merges its
//! lines, as long as every element of the result is accounted for by base,
//! ours and theirs. Anything else stays a conflict.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use yonk_core::line::{merge_lines, ConflictStyle, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::structured::json::{self, merge_config, merge_lock};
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

const ALGORITHMS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

fn yonk_with(alg: DiffAlgorithm, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = alg;
    merge_files_report(Path::new("package.json"), base, ours, theirs, &opts)
        .expect("merges")
        .outcome
}

fn yonk(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    yonk_with(DiffAlgorithm::Myers, base, ours, theirs)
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
        for alg in ALGORITHMS {
            assert!(is_conflict(&yonk_with(alg, &base, o, t)), "{alg:?}");
        }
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
            for alg in ALGORITHMS {
                let got = yonk_with(alg, &b, o, t);
                assert!(is_conflict(&got), "{name}, {alg:?}: {got:?}");
            }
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
    for alg in ALGORITHMS {
        let mut clean = 0;
        for (oi, ours) in changes("ours") {
            for (ti, theirs) in changes("theirs") {
                // The same deletion on both sides is not a clash.
                if ours == theirs {
                    continue;
                }
                let MergeOutcome::Clean(text) =
                    yonk_with(alg, &doc(&base), &doc(&ours), &doc(&theirs))
                else {
                    continue;
                };
                clean += 1;
                assert!(
                    oi.is_none() || oi != ti,
                    "{alg:?}: both changed {oi:?}: {text}"
                );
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
                    .map(|v| {
                        ["command", "when", "group"].map(|k| v[k].as_str().unwrap().to_owned())
                    })
                    .collect();
                got.sort();
                assert_eq!(got, want, "{alg:?}: {ours:?} {theirs:?}");
            }
        }
        assert!(clean > 100, "{alg:?}: only {clean} clean merges");
    }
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

/// A `package.json` from its members, each already printed at depth one.
fn package(members: &[&str]) -> String {
    format!("{{\n  {}\n}}\n", members.join(",\n  "))
}

/// The member `key`: an array of one-line-per-field objects.
fn array(key: &str, list: &[Item]) -> String {
    let list: Vec<String> = list
        .iter()
        .map(|[command, when, group]| {
            format!("    {{\n      \"command\": \"{command}\",\n      \"when\": \"{when}\",\n      \"group\": \"{group}\"\n    }}")
        })
        .collect();
    format!("\"{key}\": [\n{}\n  ]", list.join(",\n"))
}

/// `text` with every conflict replaced by its ours (or theirs) side.
fn resolve(text: &str, take_ours: bool) -> String {
    let mut out = String::new();
    // Whether the current line is in ours', theirs' or no conflict section.
    let mut section = None;
    for line in text.split_inclusive('\n') {
        match line {
            "<<<<<<< ours\n" => section = Some(true),
            "=======\n" => section = Some(false),
            ">>>>>>> theirs\n" => section = None,
            _ if section.unwrap_or(take_ours) == take_ours => out.push_str(line),
            _ => {}
        }
    }
    out
}

/// Git merges the case clean; Yonk marks `conflicts` arrays, and taking ours
/// or theirs in all of them gives `want_ours` or `want_theirs`. Also with the
/// sides swapped. Returns the unswapped text.
fn check_marked(
    [base, ours, theirs]: [&str; 3],
    [want_ours, want_theirs]: [&str; 2],
    conflicts: usize,
) -> String {
    let mut texts = Vec::new();
    for (o, t, wo, wt) in [
        (ours, theirs, want_ours, want_theirs),
        (theirs, ours, want_theirs, want_ours),
    ] {
        assert!(git(base, o, t).is_some(), "git is clean");
        let got = yonk(base, o, t);
        assert!(is_conflict(&got));
        assert_eq!(got.conflicts(), conflicts);
        let text = got.text();
        assert!(!text.contains('\0'));
        assert_eq!(text.matches("<<<<<<< ours\n").count(), conflicts, "{text}");
        for (take_ours, want) in [(true, wo), (false, wt)] {
            let resolved = resolve(text, take_ours);
            assert_eq!(resolved, want);
            serde_json::from_str::<Value>(&resolved).expect("valid JSON");
        }
        texts.push(text.to_owned());
    }
    texts.swap_remove(0)
}

/// Yonk marks the whole file, though git merges it clean.
fn check_whole_file(base: &str, ours: &str, theirs: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        assert!(git(base, o, t).is_some(), "git is clean");
        assert_eq!(
            yonk(base, o, t),
            MergeOutcome::Conflict {
                merged: format!("<<<<<<< ours\n{o}=======\n{t}>>>>>>> theirs\n"),
                conflicts: 1,
            }
        );
    }
}

#[test]
fn only_the_refused_array_is_marked() {
    let with_new_dep =
        |text: String| text.replace("\"^1.0.0\"\n", "\"^1.0.0\",\n    \"b\": \"^2.0.0\"\n");
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let text = check_marked(
        [&doc(&ten()), &doc(&o), &with_new_dep(doc(&t))],
        [&with_new_dep(doc(&o)), &with_new_dep(doc(&t))],
        1,
    );
    let start = text.find("<<<<<<<").unwrap();
    let end = text.find(">>>>>>> theirs\n").unwrap();
    assert!(text[..start].contains("\"name\""), "{text}");
    // The key line and the closing bracket are inside.
    assert!(text[start..].starts_with("<<<<<<< ours\n      \"view/title\": [\n"));
    assert!(text[..end].ends_with("      ]\n"));
    assert!(text[end..].contains("\"b\": \"^2.0.0\""), "{text}");
}

#[test]
fn each_refused_array_gets_its_own_markers() {
    let file =
        |a: &[Item], b: &[Item]| package(&[&array("a", a), "\"name\": \"x\"", &array("b", b)]);
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let (ours, theirs) = (file(&o, &o), file(&t, &t));
    let text = check_marked([&file(&ten(), &ten()), &ours, &theirs], [&ours, &theirs], 2);
    assert!(text.contains(">>>>>>> theirs\n  \"name\": \"x\",\n<<<<<<< ours\n"));
}

#[test]
fn an_array_that_merges_is_not_marked() {
    let file = |a: &[Item], b: &[Item]| package(&[&array("a", a), &array("b", b)]);
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let both = edited(ten(), [2, 9], 1);
    check_marked(
        [
            &file(&ten(), &ten()),
            &file(&o, &edited(ten(), [2], 1)),
            &file(&t, &edited(ten(), [9], 1)),
        ],
        [&file(&o, &both), &file(&t, &both)],
        1,
    );
}

#[test]
fn the_comma_after_a_marked_array_is_right_on_both_sides() {
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let (b, o, t) = (array("a", &ten()), array("a", &o), array("a", &t));
    let (name, z) = ("\"name\": \"x\"", "\"z\": 1");
    // Last member, middle member.
    for shape in [vec![name, ""], vec![name, "", z]] {
        let file = |a: &str| {
            let members: Vec<&str> = shape
                .iter()
                .map(|m| if m.is_empty() { a } else { m })
                .collect();
            package(&members)
        };
        check_marked([&file(&b), &file(&o), &file(&t)], [&file(&o), &file(&t)], 1);
    }
    // Theirs adds a key after the last member: ours' side gets its comma.
    check_marked(
        [
            &package(&[name, &b]),
            &package(&[name, &o]),
            &package(&[name, &t, z]),
        ],
        [&package(&[name, &o, z]), &package(&[name, &t, z])],
        1,
    );
}

#[test]
fn marked_arrays_follow_the_conflict_style_and_marker_size() {
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let file = |a: &str| package(&["\"name\": \"x\"", a]);
    let (b, o, t) = (array("a", &ten()), array("a", &o), array("a", &t));
    let mut opts = MergeOptions::default();
    opts.line.style = ConflictStyle::Diff3;
    opts.line.marker_size = 9;
    let got = merge_files_report(
        Path::new("package.json"),
        &file(&b),
        &file(&o),
        &file(&t),
        &opts,
    )
    .unwrap()
    .outcome;
    let want = format!(
        "{{\n  \"name\": \"x\",\n<<<<<<<<< ours\n  {o}\n||||||||| base\n  {b}\n=========\n  {t}\n>>>>>>>>> theirs\n}}\n"
    );
    assert_eq!(got.text(), want);
}

#[test]
fn any_other_clash_marks_the_whole_file() {
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let (b, o, t) = (array("a", &ten()), array("a", &o), array("a", &t));
    let name = "\"name\": \"x\"";
    // One key added on both sides, far apart, with two values.
    check_whole_file(
        &package(&[name, &b, "\"z\": 1"]),
        &package(&["\"debug\": 1", name, &o, "\"z\": 1"]),
        &package(&[name, &t, "\"z\": 1", "\"debug\": 2"]),
    );
    // Each side bumps another part of one version.
    let parts = |major: u8, minor: u8, a: &str| {
        let (major, minor) = (
            format!("\"versionMajor\": {major}"),
            format!("\"versionMinor\": {minor}"),
        );
        package(&[&major, name, "\"private\": true", &minor, a])
    };
    check_whole_file(&parts(1, 1, &b), &parts(2, 1, &o), &parts(1, 2, &t));
    // A NUL the parser lets through after a backslash, which would pass for a
    // placeholder. (Git calls such a file binary.)
    let nul = "\"n\": \"\\\0\"";
    let file = |a: &str| package(&[nul, a]);
    let got = yonk(&file(&b), &file(&o), &file(&t));
    let (o, t) = (file(&o), file(&t));
    let whole = format!("<<<<<<< ours\n{o}=======\n{t}>>>>>>> theirs\n");
    assert_eq!((got.text(), got.conflicts()), (whole.as_str(), 1));
}

#[test]
fn a_line_conflict_in_the_array_keeps_gits_markers() {
    let add = |name: &str| {
        let mut list = ten();
        list.push(item(name));
        doc(&list)
    };
    let (base, ours, theirs) = (doc(&ten()), add("ours"), add("theirs"));
    let lines = merge_lines(&base, &ours, &theirs, &Labels::default());
    assert!(!lines.is_clean());
    assert_eq!(yonk(&base, &ours, &theirs).text(), lines.text);
}

/// The member `files`: an object with `id` and a shared `when` line for each
/// id in `ids` (space separated). The shared line is what makes the diff
/// algorithms line the elements up differently.
fn files(ids: &str) -> String {
    let list: Vec<String> = ids
        .split(' ')
        .map(|id| format!("    {{\n      \"id\": \"{id}\",\n      \"when\": \"always\"\n    }}"))
        .collect();
    format!("\"files\": [\n{}\n  ]", list.join(",\n"))
}

fn files_doc(ids: &str) -> String {
    package(&["\"name\": \"x\"", &files(ids)])
}

/// Lists of ids the two line diffs merge differently.
struct Case {
    name: &'static str,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
    /// The merged ids, `None` for a conflict.
    myers: Option<&'static str>,
    histogram: Option<&'static str>,
}

/// The expected results are git's own: `git merge-file` for Myers and
/// `git merge-tree` for histogram.
const CASES: [Case; 3] = [
    Case {
        name: "A",
        base: "g d b e",
        ours: "c g d e",
        theirs: "g d e",
        myers: None,
        histogram: Some("c g d e"),
    },
    Case {
        name: "B",
        base: "a f d e",
        ours: "a f d",
        theirs: "t1 d a e",
        myers: Some("t1 d a"),
        histogram: None,
    },
    Case {
        name: "D",
        base: "c c e a b",
        ours: "o1 c c e a",
        theirs: "c t1 e a b",
        myers: Some("o1 t1 c e a"),
        histogram: Some("o1 c t1 e a"),
    },
];

#[test]
fn arrays_merge_with_the_callers_diff_algorithm() {
    for case in &CASES {
        let [b, o, t] = [case.base, case.ours, case.theirs].map(files_doc);
        for (alg, want) in ALGORITHMS.into_iter().zip([case.myers, case.histogram]) {
            for (o, t) in [(&o, &t), (&t, &o)] {
                let got = yonk_with(alg, &b, o, t);
                match want {
                    Some(ids) => assert_eq!(
                        got,
                        MergeOutcome::Clean(files_doc(ids)),
                        "{} {alg:?}",
                        case.name
                    ),
                    None => assert!(is_conflict(&got), "{} {alg:?}: {got:?}", case.name),
                }
            }
        }
    }
}

#[test]
fn default_merge_is_myers() {
    for case in &CASES {
        let [b, o, t] = [case.base, case.ours, case.theirs].map(files_doc);
        assert_eq!(
            json::merge(&b, &o, &t),
            json::merge_with(&b, &o, &t, DiffAlgorithm::Myers),
            "{}",
            case.name
        );
    }
    let [b, o, t] = [CASES[0].base, CASES[0].ours, CASES[0].theirs].map(files_doc);
    assert!(json::merge(&b, &o, &t).is_conflict());
    assert_eq!(
        json::merge_with(&b, &o, &t, DiffAlgorithm::Histogram),
        Structured::Clean(files_doc("c g d e"))
    );
}

/// The markers go around the arrays the caller's diff refuses: `files` merges
/// only with histogram, so it must not be marked.
#[test]
fn markers_use_the_callers_diff_algorithm() {
    let file = |a: &[Item], ids: &str| package(&[&array("a", a), "\"name\": \"x\"", &files(ids)]);
    let (o, t) = (edited(ten(), [5], 0), edited(ten(), [5], 2));
    let got = yonk_with(
        DiffAlgorithm::Histogram,
        &file(&ten(), "g d b e"),
        &file(&o, "c g d e"),
        &file(&t, "g d e"),
    );
    assert!(is_conflict(&got));
    assert_eq!(got.conflicts(), 1);
    let want = format!(
        "{{\n<<<<<<< ours\n  {},\n=======\n  {},\n>>>>>>> theirs\n  \"name\": \"x\",\n  {}\n}}\n",
        array("a", &o),
        array("a", &t),
        files("c g d e")
    );
    assert_eq!(got.text(), want);
    for (take_ours, list) in [(true, &o), (false, &t)] {
        let resolved = resolve(got.text(), take_ours);
        assert_eq!(resolved, file(list, "c g d e"));
        serde_json::from_str::<Value>(&resolved).expect("valid JSON");
    }
}
