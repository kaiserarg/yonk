//! New entries in a Go map returned from a function literal that is a call's
//! sole argument (bead yonk-dmcah).

use std::path::Path;
use yonk_core::line::{merge_lines, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). `check` learns whether the sides are swapped.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, bool, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (swapped, texts) in [(false, [base, ours, theirs]), (true, [base, theirs, ours])] {
            let how = format!("swapped: {swapped}, {diff:?}");
            check(&how, swapped, merge(texts, diff));
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: &str, want_swapped: &str) {
    each_way(texts, |how, swapped, got| match got {
        MergeOutcome::Clean(text) => {
            let want = if swapped { want_swapped } else { want };
            assert_eq!(text, want, "{name} ({how})");
        }
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3]) {
    each_way(texts, |how, _, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { conflicts, .. } => assert!(conflicts > 0, "{name} ({how})"),
    });
}

/// Whether git's line merge of the files is clean.
fn lines_clean([base, ours, theirs]: [&str; 3]) -> bool {
    merge_lines(base, ours, theirs, &Labels::default()).is_clean()
}

/// `shell` with the line `$` replaced by `entries`, one per line.
fn fill(shell: &str, entries: &[&str]) -> String {
    let lines: String = entries.iter().map(|e| format!("\t\t{e},\n")).collect();
    shell.replace("$\n", &lines)
}

const SHELL: &str = "package a\n\nvar A, B = \"x\", \"x\"\n\nvar m = sync.OnceValue(func() map[string]int {\n\treturn map[string]int{\n$\n\t}\n})\n";

/// The bead's fixture (`internal/checker/utilities.go`, microsoft/typescript-go)
/// with `added` after its last entry.
fn fixture(added: &[&str]) -> String {
    format!(
        "package checker\n\nimport \"sync\"\n\nvar getFeatureMap = sync.OnceValue(func() map[string][]featureMapEntry {{\n\treturn map[string][]featureMapEntry{{\n\t\t\"BigInt\": {{\n\t\t\t{{lib: \"es2020\", props: []string{{}}}},\n\t\t}},\n\t\t\"Error\": {{\n\t\t\t{{lib: \"es2022\", props: []string{{\"cause\"}}}},\n\t\t}},\n{}\t}}\n}})\n",
        added.concat()
    )
}

const ERROR_CONSTRUCTOR: &str =
    "\t\t\"ErrorConstructor\": {\n\t\t\t{lib: \"esnext\", props: []string{\"isError\"}},\n\t\t},\n";
const DISPOSABLE_STACK: &str =
    "\t\t\"DisposableStack\": {\n\t\t\t{lib: \"esnext\", props: []string{}},\n\t\t},\n";
const DATE: &str =
    "\t\t\"Date\": {\n\t\t\t{lib: \"esnext\", props: []string{\"toTemporalInstant\"}},\n\t\t},\n";

fn fixture_sides() -> [String; 3] {
    [
        fixture(&[]),
        fixture(&[ERROR_CONSTRUCTOR, DISPOSABLE_STACK]),
        fixture(&[DATE]),
    ]
}

#[test]
fn the_fixture_merges_in_both_orders() {
    let sides = fixture_sides();
    let texts = sides.each_ref().map(String::as_str);
    assert!(!lines_clean(texts));
    assert_clean(
        "fixture",
        texts,
        &fixture(&[ERROR_CONSTRUCTOR, DISPOSABLE_STACK, DATE]),
        &fixture(&[DATE, ERROR_CONSTRUCTOR, DISPOSABLE_STACK]),
    );
}

#[test]
fn other_provable_changes_merge() {
    let int = SHELL.replace("map[string]int", "map[int]int");
    let cases: &[(&str, &str, [&[&str]; 5])] = &[
        (
            "integer keys",
            &int,
            [
                &["1: 1"],
                &["1: 1", "2: 2"],
                &["1: 1", "3: 3"],
                &["1: 1", "2: 2", "3: 3"],
                &["1: 1", "3: 3", "2: 2"],
            ],
        ),
        (
            "one side adds a key, the other edits the entry before it",
            SHELL,
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 5"],
                &["\"a\": 5", "\"b\": 2"],
                &["\"a\": 5", "\"b\": 2"],
            ],
        ),
        (
            "one side adds a name, the other edits a value",
            SHELL,
            [
                &["C: 1"],
                &["C: 1", "A: 2"],
                &["C: 5"],
                &["C: 5", "A: 2"],
                &["C: 5", "A: 2"],
            ],
        ),
    ];
    for (name, shell, entries) in cases {
        let [b, o, t, want, swapped] = entries.map(|e| fill(shell, e));
        assert!(!lines_clean([&b, &o, &t]), "{name}");
        assert_clean(name, [&b, &o, &t], &want, &swapped);
    }
}

#[test]
fn unprovable_entries_stay_conflicts() {
    let cases: &[(&str, [&[&str]; 3])] = &[
        (
            "one key, two values",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 1", "\"b\": 3"],
            ],
        ),
        (
            "one key added alike beside another",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"s\": 9", "\"b\": 2"],
                &["\"a\": 1", "\"s\": 9", "\"c\": 3"],
            ],
        ),
        (
            "one entry edited two ways",
            [&["\"a\": 1"], &["\"a\": 2"], &["\"a\": 3"]],
        ),
        (
            "an entry deleted and edited",
            [&["\"a\": 1", "\"b\": 2"], &["\"a\": 1"], &["\"a\": 1", "\"b\": 3"]],
        ),
        (
            "a key renamed two ways",
            [&["\"a\": 1"], &["\"b\": 1"], &["\"c\": 1"]],
        ),
        (
            "names that may be equal",
            [&["C: 1"], &["C: 1", "A: 2"], &["C: 1", "B: 3"]],
        ),
        (
            "names of another package",
            [
                &["pkg.C: 1"],
                &["pkg.C: 1", "pkg.A: 2"],
                &["pkg.C: 1", "pkg.B: 3"],
            ],
        ),
        (
            "a string and a name",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"x\": 2"],
                &["\"a\": 1", "A: 3"],
            ],
        ),
        (
            "an escaped string",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 1", "\"\\x62\": 3"],
            ],
        ),
        (
            "a raw string",
            [
                &["\"a\": 1"],
                &["\"a\": 1", "\"b\": 2"],
                &["\"a\": 1", "`b`: 3"],
            ],
        ),
        (
            "a hexadecimal key",
            [&["1: 1"], &["1: 1", "0x10: 2"], &["1: 1", "16: 3"]],
        ),
        (
            "a comment between entries",
            [
                &["\"a\": 1,\n\t\t// more\n\t\t\"b\": 2"],
                &["\"a\": 1,\n\t\t// more\n\t\t\"b\": 2", "\"c\": 3"],
                &["\"a\": 1,\n\t\t// more\n\t\t\"b\": 2", "\"d\": 4"],
            ],
        ),
    ];
    for (name, entries) in cases {
        let sides = entries.map(|e| fill(SHELL, e));
        let texts = sides.each_ref().map(String::as_str);
        assert!(!lines_clean(texts), "{name}: the line merge is clean");
        assert_conflict(name, texts);
    }
}

#[test]
fn other_shapes_stay_conflicts() {
    let call = "sync.OnceValue(func() map[string]int {\n\treturn map[string]int{\n$\n\t}\n})";
    let wrap = |value: &str| format!("package a\n\nvar m = {value}\n");
    let same = |value: &str| [wrap(value), wrap(value), wrap(value)];
    let keyed = ["\"a\": 1", "\"b\": 2", "\"c\": 3"];
    let typed = call.replace("return map[string]int", "return map[string]int64");
    let signature = call.replace("func() map[string]int", "func() any");
    let cases: Vec<(&str, [String; 3], [&str; 3])> = vec![
        ("one side changes the map type", [wrap(call), wrap(&typed), wrap(call)], keyed),
        ("one side changes the signature", [wrap(call), wrap(&signature), wrap(call)], keyed),
        ("a statement before return", same(&call.replace("\treturn", "\tf()\n\treturn")), keyed),
        ("an argument after", same(&call.replace("\n})", "\n}, 1)")), keyed),
        ("an argument before", same(&call.replace("(func", "(1, func")), keyed),
        ("two results", same(&call.replace("\n\t}\n", "\n\t}, nil\n")), keyed),
        (
            "called directly",
            same("func() map[string]int {\n\treturn map[string]int{\n$\n\t}\n}()"),
            keyed,
        ),
        ("a named type", same(&call.replace("return map[string]int", "return M")), keyed),
        (
            "a slice",
            same(&call.replace("map[string]int", "[]T")),
            ["{1}", "{2}", "{3}"],
        ),
    ];
    for (name, shells, [first, one, two]) in &cases {
        let [b, o, t] = shells;
        let sides = [
            fill(b, &[first]),
            fill(o, &[first, one]),
            fill(t, &[first, two]),
        ];
        assert_ne!(sides[0], sides[1], "{name}");
        let texts = sides.each_ref().map(String::as_str);
        assert!(!lines_clean(texts), "{name}: the line merge is clean");
        assert_conflict(name, texts);
    }
}

#[test]
fn one_key_added_at_opposite_ends_conflicts() {
    let kept = ["\"a\": 1", "\"b\": 2", "\"c\": 3", "\"d\": 4", "\"e\": 5", "\"f\": 6"];
    for (name, first, last) in [
        ("different values", "\"n\": 1", "\"n\": 9"),
        ("the same value", "\"n\": 1", "\"n\": 1"),
        ("two names of one string", "A: 1", "B: 9"),
    ] {
        let sides = [
            fill(SHELL, &kept),
            fill(SHELL, &[&[first], &kept[..]].concat()),
            fill(SHELL, &[&kept[..], &[last]].concat()),
        ];
        let texts = sides.each_ref().map(String::as_str);
        assert!(lines_clean(texts), "{name}: the line merge conflicts");
        assert_conflict(name, texts);
    }
}

/// Every mix of keeping, editing and deleting two entries and adding none,
/// one or two: a clean result holds each key once, with its three-way value.
#[test]
fn a_clean_merge_holds_the_three_way_value_of_every_key() {
    type Entries = Vec<(&'static str, String)>;
    let side = |tag: &str| -> Vec<Entries> {
        let mut out = Vec::new();
        for n in 0..36 {
            let mut entries = Entries::new();
            for (key, how) in [("a", n % 3), ("b", n / 3 % 3)] {
                match how {
                    0 => entries.push((key, "base".to_owned())),
                    1 => entries.push((key, tag.to_owned())),
                    _ => {}
                }
            }
            for (key, bit) in [("c", 1), ("d", 2)] {
                if (n / 9) & bit != 0 {
                    entries.push((key, tag.to_owned()));
                }
            }
            out.push(entries);
        }
        out
    };
    let text = |entries: &Entries| {
        let lines: Vec<String> = entries.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect();
        fill(SHELL, &lines.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let get = |entries: &Entries, key: &str| {
        entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())
    };
    let base: Entries = ["a", "b"].map(|k| (k, "base".to_owned())).into();
    let mut merged_by_key = 0;
    for ours in side("ours") {
        for theirs in side("theirs") {
            let sides = [text(&base), text(&ours), text(&theirs)];
            let texts = sides.each_ref().map(String::as_str);
            let by_lines = lines_clean(texts);
            each_way(texts, |how, _, got| {
                let MergeOutcome::Clean(got) = got else { return };
                merged_by_key += usize::from(!by_lines);
                for key in ["a", "b", "c", "d"] {
                    let [b, o, t] = [&base, &ours, &theirs].map(|e| get(e, key));
                    let want = if o == t || t == b {
                        o
                    } else {
                        assert_eq!(o, b, "{key} changed two ways ({how}):\n{got}");
                        t
                    };
                    let prefix = format!("\"{key}\": ");
                    let found: Vec<&str> = got
                        .lines()
                        .filter_map(|l| l.trim().strip_prefix(prefix.as_str()))
                        .map(|v| v.trim_end_matches(','))
                        .collect();
                    let want: Vec<&str> = want.as_deref().into_iter().collect();
                    assert_eq!(found, want, "{key} ({how}), {texts:?}:\n{got}");
                }
            });
        }
    }
    assert!(merged_by_key > 0, "the key merge resolved nothing");
}

#[test]
fn truncated_files_never_panic() {
    let [base, ours, theirs] = fixture_sides();
    for (end, _) in ours.char_indices() {
        let cut = |s: &str| s.get(..end).unwrap_or(s).to_owned();
        for texts in [
            [base.as_str(), &cut(&ours), theirs.as_str()],
            [&cut(&base), &cut(&ours), &cut(&theirs)],
        ] {
            merge(texts, DiffAlgorithm::Myers);
        }
    }
}
