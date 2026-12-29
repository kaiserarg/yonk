//! One member added by both sides to a TypeScript or JavaScript type that one
//! side renames, or to a type inside a function (bead yonk-tax4b), and one
//! that the sides spell in two ways, `'a\x62'` and `ab` (bead yonk-cw5k9.83).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// A list of members to fill in.
struct Shell {
    name: &'static str,
    path: &'static str,
    /// The file, with `$` for the members and `S` for the type's name.
    text: &'static str,
    /// The members that are always there, one per line.
    rest: [&'static str; 4],
    /// One member, as each side writes it, and one of another name.
    ours: &'static str,
    theirs: &'static str,
    other: &'static str,
    /// Whether one side renames the type.
    renamed: bool,
}

const FIELDS: [&str; 4] = ["b = 1;", "c = 1;", "d = 1;", "e = 1;"];
const PROPERTIES: [&str; 4] = ["b: number;", "c: number;", "d: number;", "e: number;"];

const INTERFACE: Shell = Shell {
    name: "interface",
    path: "a.ts",
    text: "interface S {\n$}\n",
    rest: PROPERTIES,
    ours: "n: number;",
    theirs: "n: string;",
    other: "m: string;",
    renamed: true,
};

const CLASS: Shell = Shell {
    name: "class",
    path: "a.ts",
    text: "class S {\n$}\n",
    rest: FIELDS,
    ours: "n = 1;",
    theirs: "n = 2;",
    other: "m = 2;",
    renamed: true,
};

const SHELLS: &[Shell] = &[
    INTERFACE,
    Shell {
        name: "enum",
        text: "enum S {\n$}\n",
        rest: ["b = 11,", "c = 12,", "d = 13,", "e = 14,"],
        ours: "n = 1,",
        theirs: "n = 2,",
        other: "m = 2,",
        ..INTERFACE
    },
    CLASS,
    Shell {
        name: "JavaScript class",
        path: "a.js",
        ..CLASS
    },
    Shell {
        name: "class with methods",
        rest: ["b() {}", "c = 1;", "d() {}", "e() {}"],
        ..CLASS
    },
    Shell {
        name: "class in a function",
        text: "function f() {\n  class S {\n$  }\n}\n",
        ..CLASS
    },
    Shell {
        name: "type in a function",
        text: "function f() {\n  type S = {\n$  };\n}\n",
        renamed: false,
        ..INTERFACE
    },
];

impl Shell {
    /// The file with `first` before the other members and `last` after them.
    fn fill(&self, first: &str, last: &str) -> String {
        let members: String = [first]
            .iter()
            .chain(&self.rest)
            .chain([&last])
            .filter(|m| !m.is_empty())
            .map(|m| format!("  {m}\n"))
            .collect();
        self.text.replace('$', &members)
    }

    /// `text` after the rename, if this shell has one.
    fn rename(&self, text: &str) -> String {
        if !self.renamed {
            return text.to_owned();
        }
        let new = text.replace(" S ", " T ");
        assert_ne!(new, text, "{}", self.name);
        new
    }

    /// Ours adds `first` and theirs adds `last`, with the rename on either
    /// side: `[base, ours, theirs]`. Only the first can merge clean: in the
    /// second, the rename is next to the line that the other side adds, which
    /// is a conflict whatever the names.
    fn sides(&self, first: &str, last: &str) -> [[String; 3]; 2] {
        let texts = || {
            [
                self.fill("", ""),
                self.fill(first, ""),
                self.fill("", last),
            ]
        };
        let [base, ours, theirs] = texts();
        let renamed = [base, self.rename(&ours), theirs];
        let [base, ours, theirs] = texts();
        [renamed, [base, ours, self.rename(&theirs)]]
    }
}

fn merge(path: &str, [base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram).
fn each_way(shell: &Shell, texts: &[String; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    let [base, ours, theirs] = texts.each_ref().map(String::as_str);
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, texts) in [
            ("as is", [base, ours, theirs]),
            ("swapped", [base, theirs, ours]),
        ] {
            check(
                &format!("{}, {order}, {diff:?}", shell.name),
                merge(shell.path, texts, diff),
            );
        }
    }
}

fn assert_clean(shell: &Shell, texts: &[String; 3], want: &str) {
    each_way(shell, texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(shell: &Shell, texts: &[String; 3], holds: &[&str]) {
    each_way(shell, texts, |how, got| match got {
        MergeOutcome::Clean(text) => panic!("{how} merges clean:\n{text}"),
        MergeOutcome::Conflict { merged, conflicts } => {
            assert!(conflicts > 0, "{how}");
            for part in holds {
                assert!(merged.contains(part), "{how}: no {part}\n{merged}");
            }
        }
    });
}

#[test]
fn one_member_added_twice_conflicts() {
    for shell in SHELLS {
        for texts in shell.sides(shell.ours, shell.theirs) {
            assert_conflict(shell, &texts, &[shell.ours, shell.theirs]);
        }
    }
}

#[test]
fn different_members_merge_clean() {
    for shell in SHELLS {
        let want = shell.rename(&shell.fill(shell.ours, shell.other));
        let [texts, _] = shell.sides(shell.ours, shell.other);
        assert_clean(shell, &texts, &want);
    }
}

#[test]
fn one_line_from_both_sides_is_never_there_twice() {
    for shell in SHELLS {
        for texts in shell.sides(shell.ours, shell.ours) {
            each_way(shell, &texts, |how, got| {
                if let MergeOutcome::Clean(text) = got {
                    assert_eq!(text.matches(shell.ours).count(), 1, "{how}\n{text}");
                }
            });
        }
        // At one place, with the rename on one side.
        let [base, added] = [shell.fill("", ""), shell.fill("", shell.ours)];
        let renamed = shell.rename(&added);
        assert_clean(shell, &[base, added, renamed.clone()], &renamed);
    }
}

#[test]
fn a_repeat_that_an_input_has_is_left_alone() {
    for shell in SHELLS {
        let tail = |text: &str, value: u8| format!("{text}\nfunction g() {{\n  return {value};\n}}\n");
        let once = shell.fill("", "");
        let twice = shell.fill(shell.ours, shell.theirs);
        let want = tail(&shell.rename(&twice), 2);
        assert_clean(
            shell,
            &[
                tail(&twice, 1),
                tail(&shell.rename(&twice), 1),
                tail(&twice, 2),
            ],
            &want,
        );
        assert_clean(
            shell,
            &[
                tail(&once, 1),
                tail(&shell.rename(&twice), 1),
                tail(&once, 2),
            ],
            &want,
        );
    }
}

#[test]
fn overloads_and_accessors_merge_clean() {
    let cases = [
        (&INTERFACE, "n(a: string): void;", "n(a: number): void;"),
        (&INTERFACE, "get n(): number;", "set n(v: number);"),
        (&CLASS, "get n() { return 1; }", "set n(v) {}"),
    ];
    for (shell, first, last) in cases {
        let want = shell.rename(&shell.fill(first, last));
        let [texts, _] = shell.sides(first, last);
        assert_clean(shell, &texts, &want);
    }
}

/// Lists that no side renames, where each side spells one name its own way.
/// `other` is another name than `ours`.
const SPELLINGS: &[Shell] = &[
    Shell {
        name: "interface, string",
        ours: r"'a\x62': string;",
        theirs: "ab: number;",
        other: "ac: number;",
        renamed: false,
        ..INTERFACE
    },
    Shell {
        name: "interface, number",
        ours: "0x1: string;",
        theirs: "1: number;",
        other: "2: number;",
        renamed: false,
        ..INTERFACE
    },
    Shell {
        name: "class, string",
        ours: r"'a\x62' = 's';",
        theirs: "ab = 1;",
        other: "ac = 1;",
        renamed: false,
        ..CLASS
    },
    Shell {
        name: "class, number",
        ours: "0x1 = 's';",
        theirs: "1 = 2;",
        other: "2 = 2;",
        renamed: false,
        ..CLASS
    },
    Shell {
        name: "enum, string",
        text: "enum S {\n$}\n",
        rest: ["b = 11,", "c = 12,", "d = 13,", "e = 14,"],
        ours: r"'a\x62' = 's',",
        theirs: "ab = 2,",
        other: "ac = 2,",
        renamed: false,
        ..INTERFACE
    },
];

impl Shell {
    /// `[base, ours, theirs]` where both sides add their line at the end.
    fn both_last(&self, ours: &str, theirs: &str) -> [String; 3] {
        [self.fill("", ""), self.fill("", ours), self.fill("", theirs)]
    }

    /// The same where ours adds its line first and theirs last.
    fn first_and_last(&self, first: &str, last: &str) -> [String; 3] {
        [
            self.fill("", ""),
            self.fill(first, ""),
            self.fill("", last),
        ]
    }
}

#[test]
fn one_member_in_two_spellings_conflicts() {
    for shell in SPELLINGS {
        for texts in [
            shell.both_last(shell.ours, shell.theirs),
            shell.first_and_last(shell.ours, shell.theirs),
            shell.first_and_last(shell.theirs, shell.ours),
        ] {
            assert_conflict(shell, &texts, &[shell.ours, shell.theirs]);
        }
    }
}

#[test]
fn an_escaped_name_beside_another_merges_clean() {
    for shell in SPELLINGS {
        let texts = shell.both_last(shell.ours, shell.other);
        each_way(shell, &texts, |how, got| match got {
            // The order of the two follows the sides.
            MergeOutcome::Clean(text) => {
                for part in [shell.ours, shell.other] {
                    assert_eq!(text.matches(part).count(), 1, "{how}: {part}\n{text}");
                }
            }
            MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
        });
        if shell.name.starts_with("interface") {
            let texts = shell.first_and_last(shell.ours, shell.other);
            assert_clean(shell, &texts, &shell.fill(shell.ours, shell.other));
        }
    }
}

#[test]
fn two_spellings_that_an_input_has_are_left_alone() {
    for shell in SPELLINGS {
        let tail = |text: &str, value: u8| format!("{text}\nfunction g() {{\n  return {value};\n}}\n");
        let once = shell.fill("", "");
        let twice = shell.fill(shell.ours, shell.theirs);
        let want = tail(&twice, 2);
        for base in [&twice, &once] {
            assert_clean(
                shell,
                &[tail(base, 1), tail(&twice, 1), tail(base, 2)],
                &want,
            );
        }
    }
}

#[test]
fn overloads_and_accessors_in_two_spellings_merge_clean() {
    let shell = &SPELLINGS[0];
    for (first, last) in [
        (r"'a\x62'(a: string): void;", "ab(a: number): void;"),
        (r"get 'a\x62'(): number;", "set ab(v: number);"),
    ] {
        let texts = shell.first_and_last(first, last);
        assert_clean(shell, &texts, &shell.fill(first, last));
    }
}
