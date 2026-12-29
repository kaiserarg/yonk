//! One name added by both sides to a Go list of declarations: a parameter, a
//! `const (` or `var (` group inside a function, or the cases of a type switch
//! (bead yonk-pzb8d).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, texts) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            check(&format!("{order}, {diff:?}"), merge(texts, diff));
        }
    }
}

fn assert_clean(name: &str, texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({how})"),
        MergeOutcome::Conflict { merged, .. } => panic!("{name} ({how}) conflicts:\n{merged}"),
    });
}

fn assert_conflict(name: &str, texts: [&str; 3], holds: &[&str]) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{name} ({how}) merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{name} ({how})");
            for part in holds {
                assert!(merged.contains(part), "{name} ({how}): no {part}\n{merged}");
            }
        }
    });
}

/// A list with four entries, one per line, where `$` stands in `shell`.
struct List {
    name: &'static str,
    shell: &'static str,
    entries: [&'static str; 4],
    /// One name, declared differently by each side.
    clash: [&'static str; 2],
    /// Another name than those of `clash`.
    other: &'static str,
}

impl List {
    /// The text with `first` before the entries and `last` after them.
    fn fill(&self, first: &str, last: &str) -> String {
        let lines: String = [first]
            .iter()
            .chain(&self.entries)
            .chain(&[last])
            .filter(|entry| !entry.is_empty())
            .map(|entry| format!("\t{entry}\n"))
            .collect();
        self.shell.replace("$\n", &lines)
    }
}

const PARAMS: [&str; 4] = ["a int,", "b int,", "c int,", "d int,"];
const VALUES: [&str; 4] = ["a = 11", "b = 12", "c = 13", "d = 14"];

const FUNCTION: List = List {
    name: "function",
    shell: "package p\n\nfunc f(\n$\n) {}\n",
    entries: PARAMS,
    clash: ["n int,", "n string,"],
    other: "m string,",
};

const LOCAL_CONST: List = List {
    name: "local const group",
    shell: "package p\n\nfunc f() {\n\tconst (\n$\n\t)\n}\n",
    entries: VALUES,
    clash: ["n = 1", "n = 2"],
    other: "m = 2",
};

const LISTS: &[List] = &[
    FUNCTION,
    List {
        name: "method",
        shell: "package p\n\ntype T struct{}\n\nfunc (t *T) f(\n$\n) int {\n\treturn 0\n}\n",
        ..FUNCTION
    },
    List {
        name: "closure",
        shell: "package p\n\nfunc g() any {\n\treturn func(\n$\n\t) {}\n}\n",
        ..FUNCTION
    },
    List {
        name: "function type",
        shell: "package p\n\ntype F func(\n$\n) error\n",
        ..FUNCTION
    },
    List {
        name: "named results",
        shell: "package p\n\nfunc f() (\n$\n) {\n\treturn\n}\n",
        ..FUNCTION
    },
    LOCAL_CONST,
    List {
        name: "local var group",
        shell: "package p\n\nfunc f() {\n\tvar (\n$\n\t)\n}\n",
        ..LOCAL_CONST
    },
    List {
        name: "top-level const group",
        shell: "package p\n\nconst (\n$\n)\n",
        ..LOCAL_CONST
    },
    List {
        name: "type switch",
        shell: "package p\n\nfunc f(x any) int {\n\tswitch x.(type) {\n$\n\t}\n\treturn 0\n}\n",
        entries: [
            "case int:\n\t\treturn 1",
            "case bool:\n\t\treturn 2",
            "case string:\n\t\treturn 3",
            "case uint:\n\t\treturn 4",
        ],
        clash: ["case error:\n\t\treturn 8", "case error:\n\t\treturn 9"],
        other: "case rune:\n\t\treturn 9",
    },
];

#[test]
fn one_name_declared_twice_conflicts() {
    for list in LISTS {
        let [one, two] = list.clash;
        assert_conflict(
            list.name,
            [&list.fill("", ""), &list.fill(one, ""), &list.fill("", two)],
            &[one, two],
        );
    }
}

#[test]
fn different_names_merge_clean() {
    for list in LISTS {
        let one = list.clash[0];
        assert_clean(
            list.name,
            [
                &list.fill("", ""),
                &list.fill(one, ""),
                &list.fill("", list.other),
            ],
            &list.fill(one, list.other),
        );
    }
}

#[test]
fn the_blank_name_may_repeat() {
    for (list, one, two) in [
        (&FUNCTION, "_ int,", "_ string,"),
        (&LOCAL_CONST, "_ = 1", "_ = 2"),
    ] {
        assert_clean(
            list.name,
            [&list.fill("", ""), &list.fill(one, ""), &list.fill("", two)],
            &list.fill(one, two),
        );
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for list in LISTS {
        let one = list.clash[0];
        let texts = [&list.fill("", ""), &list.fill(one, ""), &list.fill("", one)];
        each_way(texts.map(|t| t.as_str()), |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(one).count(), 1, "{} ({how})\n{text}", list.name);
            }
        });
    }
}

#[test]
fn a_repeat_that_an_input_has_is_left_alone() {
    let function = |value: u8| format!("\nfunc other() int {{\n\treturn {value}\n}}\n");
    for list in LISTS {
        let once = list.fill("", "");
        let twice = list.fill(list.clash[0], list.clash[1]);
        let edit = |text: &str, entry: usize| {
            let old = list.entries[entry];
            let new = match old.contains("int,") {
                true => old.replace("int,", "bool,"),
                false => format!("{old}0"),
            };
            text.replace(old, &new)
        };
        let ours = edit(&twice, 0);
        let theirs = edit(&twice, 3);
        assert_clean(
            &format!("{}, base repeats it", list.name),
            [&twice, &ours, &theirs],
            &edit(&ours, 3),
        );
        // Two top-level constants of one name are two units, matched by name.
        if list.name == "top-level const group" {
            continue;
        }
        assert_clean(
            &format!("{}, one side repeats it", list.name),
            [
                &format!("{once}{}", function(1)),
                &format!("{twice}{}", function(1)),
                &format!("{once}{}", function(2)),
            ],
            &format!("{twice}{}", function(2)),
        );
    }
}

#[test]
fn two_lists_are_not_mixed_up() {
    let functions = |a: &str, b: &str| {
        let second = FUNCTION.fill("", b).replace("package p\n", "");
        format!("{}{}", FUNCTION.fill(a, ""), second.replace("f(", "g("))
    };
    let group = |first: &str, last: &str| {
        LOCAL_CONST
            .fill(first, last)
            .replace("package p\n\nfunc f() {\n", "\t{\n")
            .replace("\t)\n}\n", "\t)\n\t}\n")
    };
    let blocks =
        |a: &str, b: &str| format!("package p\n\nfunc f() {{\n{}{}}}\n", group(a, ""), group("", b));
    let [int, string] = FUNCTION.clash;
    let [one, two] = LOCAL_CONST.clash;
    for (name, texts) in [
        (
            "two functions",
            [("", ""), (int, ""), ("", string), (int, string)].map(|(a, b)| functions(a, b)),
        ),
        (
            "two blocks",
            [("", ""), (one, ""), ("", two), (one, two)].map(|(a, b)| blocks(a, b)),
        ),
    ] {
        let [base, ours, theirs, want] = &texts;
        assert_clean(name, [base, ours, theirs], want);
    }
}
