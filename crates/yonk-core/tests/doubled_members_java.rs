//! One name added by both sides at different places of one Java list: a class
//! that one side renames, a record, or an annotation (bead yonk-vd101).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [base, ours, theirs]) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("A.java"), base, ours, theirs, &opts)
                .expect("merge never errors");
            check(&format!("{order}, {diff:?}"), got);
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

/// A list of the file `shell`, whose `$` line stands for its entries.
struct List {
    name: &'static str,
    shell: &'static str,
    /// An entry, with `NAME`, `TYPE` and `1`.
    entry: &'static str,
    /// The type's header, for a list that is only merged by lines when one
    /// side renames the type `S` in it.
    header: Option<&'static str>,
}

const LISTS: &[List] = &[
    List {
        name: "class",
        shell: "class S {\n$\n}\n",
        entry: "TYPE NAME;",
        header: Some("class S"),
    },
    List {
        name: "class with a method",
        shell: "class S {\n$\n\n    int get() {\n        return 1;\n    }\n}\n",
        entry: "TYPE NAME;",
        header: Some("class S"),
    },
    List {
        name: "interface",
        shell: "interface S {\n$\n}\n",
        entry: "TYPE NAME = null;",
        header: Some("interface S"),
    },
    List {
        name: "enum",
        shell: "enum S {\n    RED, BLUE;\n\n$\n}\n",
        entry: "TYPE NAME;",
        header: Some("enum S"),
    },
    List {
        name: "record",
        shell: "record S(\n$\n    int z) {}\n",
        entry: "TYPE NAME,",
        header: None,
    },
    List {
        name: "record with a body",
        shell: "record S(\n$\n    int z) {\n    int sum() {\n        return z;\n    }\n}\n",
        entry: "TYPE NAME,",
        header: None,
    },
    List {
        name: "annotation of a class",
        shell: "@A(\n$\n    z = 1)\nclass S {\n    int get() {\n        return 1;\n    }\n}\n",
        entry: "NAME = VALUE,",
        header: None,
    },
    List {
        name: "annotation of a method",
        shell: "class S {\n    @A(\n$\n    z = 1)\n    int get() {\n        return 1;\n    }\n}\n",
        entry: "NAME = VALUE,",
        header: None,
    },
];

/// The type and the value of an entry.
const FIRST: (&str, &str) = ("int", "1");
const LAST: (&str, &str) = ("String", "2");

impl List {
    fn line(&self, name: &str, (ty, value): (&str, &str)) -> String {
        let entry = self.entry.replace("TYPE", ty).replace("NAME", name);
        format!("    {}\n", entry.replace("VALUE", value))
    }

    /// The file with four entries, `first` before and `last` after them.
    fn file(&self, first: &str, last: &str) -> String {
        let four: String = ["b", "c", "d", "e"]
            .iter()
            .map(|name| self.line(name, ("long", "7")))
            .collect();
        self.shell.replace("$\n", &[first, &four, last].concat())
    }

    /// `text` with the type renamed to `T`.
    fn renamed(&self, text: &str) -> String {
        self.header.map_or_else(
            || text.to_owned(),
            |h| text.replace(h, &h.replace('S', "T")),
        )
    }

    /// Base, a side that adds `first`, one that adds `last`, and both
    /// additions. One side renames the type if the list has to have that:
    /// either one, in turn.
    fn versions(&self, first: &str, last: &str) -> Vec<[String; 4]> {
        let [base, one, two, both] = [("", ""), (first, ""), ("", last), (first, last)]
            .map(|(first, last)| self.file(first, last));
        let both = self.renamed(&both);
        let by_one = [base.clone(), self.renamed(&one), two.clone(), both.clone()];
        let by_two = [base, one, self.renamed(&two), both];
        if self.header.is_some() {
            vec![by_one, by_two]
        } else {
            vec![by_one]
        }
    }
}

#[test]
fn one_name_at_two_places_conflicts() {
    for list in LISTS {
        let (first, last) = (list.line("n", FIRST), list.line("n", LAST));
        for [base, one, two, _] in list.versions(&first, &last) {
            assert_conflict(list.name, [&base, &one, &two], &[first.trim(), last.trim()]);
        }
    }
}

#[test]
fn two_names_at_two_places_merge_clean() {
    for list in LISTS {
        let (first, last) = (list.line("n", FIRST), list.line("m", LAST));
        // The side that adds the first line renames: the other one's rename
        // would touch that line.
        let [base, one, two, both] = &list.versions(&first, &last)[0];
        assert_clean(list.name, [base, one, two], both);
    }
}

#[test]
fn the_same_line_of_both_sides_is_never_there_twice() {
    for list in LISTS {
        let line = list.line("n", FIRST);
        for [base, one, two, _] in list.versions(&line, &line) {
            each_way([&base, &one, &two], |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    let n = text.matches(&line).count();
                    assert_eq!(n, 1, "{} ({how}):\n{text}", list.name);
                }
            });
        }
    }
}

#[test]
fn a_repeat_of_the_inputs_adds_no_conflict() {
    let more = |text: &str| {
        format!("{text}\nclass Other {{\n    int f() {{\n        return 1;\n    }}\n}}\n")
    };
    for list in LISTS {
        let plain = more(&list.file("", ""));
        let twice = more(&list.file(&list.line("n", FIRST), &list.line("n", LAST)));
        let edit = |text: &str| {
            text.replace(
                "int f() {\n        return 1;",
                "int f() {\n        return 2;",
            )
        };
        // In base already, and in one side only.
        let renamed = list.renamed(&twice);
        assert_clean(
            list.name,
            [&twice, &renamed, &edit(&twice)],
            &edit(&renamed),
        );
        assert_clean(list.name, [&plain, &twice, &edit(&plain)], &edit(&twice));
    }
}

#[test]
fn overloads_in_a_renamed_class_merge_clean() {
    let class = |name: &str, first: &str, last: &str| {
        let mid: String = ["b", "c", "d", "e"]
            .iter()
            .map(|m| format!("    int {m}() {{\n        return 7;\n    }}\n\n"))
            .collect();
        format!("class {name} {{\n{first}{mid}{last}    int z;\n}}\n")
    };
    let by_int = "    void n(int a) {\n        run(a);\n    }\n\n";
    let by_text = "    void n(String a) {\n        log(a);\n    }\n\n";
    let field = "    int n;\n\n";
    for (name, first, last) in [
        ("overloads", by_int, by_text),
        ("a field and a method", field, by_text),
        ("a method and a field", by_int, field),
    ] {
        let base = class("S", "", "");
        let want = class("T", first, last);
        assert_clean(
            name,
            [&base, &class("T", first, ""), &class("S", "", last)],
            &want,
        );
    }
}

#[test]
fn text_that_does_not_parse_is_not_judged() {
    // Merged by lines, as before.
    let list = &LISTS[0];
    let broken = |first: &str, last: &str| format!("{}class {{{{ )\n", list.file(first, last));
    let (first, last) = (list.line("n", FIRST), list.line("n", LAST));
    assert_clean(
        "broken",
        [&broken("", ""), &broken(&first, ""), &broken("", &last)],
        &broken(&first, &last),
    );
}
