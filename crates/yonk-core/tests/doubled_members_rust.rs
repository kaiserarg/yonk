//! One name added by both sides to a list of a Rust type (bead yonk-5la1e).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.rs"), base, ours, theirs, &opts).expect("merge never errors")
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

/// A list with four entries, to which each side adds one.
struct Case {
    name: &'static str,
    /// The text around the list, which is the line `$`.
    shell: &'static str,
    /// The entries that are there, one per line.
    entries: &'static str,
    /// The entry one side adds first, and the one the other adds last.
    added: [&'static str; 2],
    /// `added[1]` under another name.
    other: &'static str,
    /// What a side renames, if the list is only then merged by lines.
    rename: Option<[&'static str; 2]>,
}

impl Case {
    /// The shell with `first` before and `last` after the four entries.
    fn fill(&self, first: &str, last: &str) -> String {
        let line = |entry: &str| match entry {
            "" => String::new(),
            e => format!("    {e}\n"),
        };
        let list = format!("{}{}{}", line(first), self.entries, line(last));
        self.shell.replace("$\n", &list)
    }

    fn renamed(&self, text: &str) -> String {
        let Some([from, to]) = self.rename else {
            return text.to_owned();
        };
        let new = text.replace(from, to);
        assert_ne!(new, text, "{}", self.name);
        new
    }

    /// Base, the side that adds `first` and the side that adds `last`, for
    /// each side that can rename the type.
    fn sides(&self, first: &str, last: &str) -> Vec<[String; 3]> {
        let [base, one, two] = [("", ""), (first, ""), ("", last)].map(|(f, l)| self.fill(f, l));
        let mut out = vec![[base.clone(), self.renamed(&one), two.clone()]];
        if self.rename.is_some() {
            out.push([base, one, self.renamed(&two)]);
        }
        out
    }
}

const FIELDS: &str = "    a: i32,\n    b: i32,\n    c: i32,\n    d: i32,\n";

const IN_FUNCTION: Case = Case {
    name: "struct in a function",
    shell: "fn f() {\n    struct S {\n$\n    }\n    g();\n}\n",
    entries: FIELDS,
    added: ["n: i32,", "n: String,"],
    other: "m: String,",
    rename: None,
};

const CASES: &[Case] = &[
    Case {
        name: "struct",
        shell: "struct S {\n$\n}\n",
        entries: FIELDS,
        added: ["n: i32,", "n: String,"],
        other: "m: String,",
        rename: Some(["struct S", "struct T"]),
    },
    Case {
        name: "trait",
        shell: "trait S {\n$\n}\n",
        entries: "    fn a(&self);\n    fn b(&self);\n    fn c(&self);\n    fn d(&self);\n",
        added: ["fn n(&self);", "fn n(&self, x: i32);"],
        other: "fn m(&self, x: i32);",
        rename: Some(["trait S", "trait T"]),
    },
    Case {
        name: "enum",
        shell: "enum S {\n$\n}\n",
        entries: "    A,\n    B,\n    C,\n    D,\n",
        added: ["N,", "N(i32),"],
        other: "M(i32),",
        rename: Some(["enum S", "enum T"]),
    },
    IN_FUNCTION,
    Case {
        name: "literal",
        shell: "fn f() -> S {\n    S {\n$\n    }\n}\n",
        entries: "    a: 1,\n    b: 1,\n    c: 1,\n    d: 1,\n",
        added: ["n: 1,", "n: 2,"],
        other: "m: 2,",
        rename: None,
    },
    Case {
        name: "impl",
        shell: "impl S {\n$\n}\n",
        entries: "    fn a() {}\n    fn b() {}\n    fn c() {}\n    fn d() {}\n",
        added: ["fn n() {}", "fn n(x: i32) {}"],
        other: "fn m(x: i32) {}",
        rename: Some(["impl S", "impl T"]),
    },
    Case {
        name: "union",
        shell: "union S {\n$\n}\n",
        entries: FIELDS,
        added: ["n: i32,", "n: u32,"],
        other: "m: u32,",
        rename: Some(["union S", "union T"]),
    },
];

#[test]
fn one_name_twice_conflicts() {
    for case in CASES {
        let [first, last] = case.added;
        for [base, ours, theirs] in case.sides(first, last) {
            assert_conflict(case.name, [&base, &ours, &theirs], &case.added);
        }
    }
}

#[test]
fn different_names_merge_clean() {
    for case in CASES {
        let first = case.added[0];
        // Not the other side renaming: `first` is next to the renamed line,
        // which conflicts by lines.
        let [base, ours, theirs] = &case.sides(first, case.other)[0];
        let want = case.renamed(&case.fill(first, case.other));
        assert_clean(case.name, [base, ours, theirs], &want);
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for case in CASES {
        let line = case.added[0];
        for [base, ours, theirs] in case.sides(line, line) {
            assert_conflict(case.name, [&base, &ours, &theirs], &[line]);
        }
        // At one place.
        let base = case.fill("", "");
        let theirs = case.fill(line, "");
        let ours = case.renamed(&theirs);
        each_way([&base, &ours, &theirs], |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(line).count(), 1, "{} ({how})\n{text}", case.name);
            }
        });
    }
}

#[test]
fn a_repeat_that_an_input_has_is_left_alone() {
    let [first, last] = IN_FUNCTION.added;
    let twice = IN_FUNCTION.fill(first, last);
    let ours = twice.replace("a: i32", "a: u8");
    let theirs = twice.replace("g();", "h();");
    let want = ours.replace("g();", "h();");
    assert_clean("base repeats it", [&twice, &ours, &theirs], &want);

    let once = IN_FUNCTION.fill("", "");
    assert_clean(
        "one side repeats it",
        [&once, &twice, &once.replace("g();", "h();")],
        &twice.replace("g();", "h();"),
    );
}

#[test]
fn members_under_different_cfgs_merge_clean() {
    let [unix, windows] = [
        "#[cfg(unix)]\n    n: i32,",
        "#[cfg(windows)]\n    n: String,",
    ];
    for [base, ours, theirs] in IN_FUNCTION.sides(unix, windows) {
        assert_clean(
            "two cfgs",
            [&base, &ours, &theirs],
            &IN_FUNCTION.fill(unix, windows),
        );
    }
    for [base, ours, theirs] in IN_FUNCTION.sides(unix, "n: String,") {
        assert_conflict("one cfg", [&base, &ours, &theirs], &[unix, "n: String,"]);
    }
}
