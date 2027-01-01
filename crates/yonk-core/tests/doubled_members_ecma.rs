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

/// An interface under `head` to which ours adds `ours` and theirs `theirs`,
/// merged both ways round: whether each result conflicts.
fn keyed(head: &str, ours: &str, theirs: &str) -> [bool; 2] {
    let file = |added: &str| {
        format!(
            "{head}export interface T {{\n  k1: string;\n  k2: string;\n  k3: string;\n  \
             k4: string;\n{added}}}\n"
        )
    };
    let [base, ours, theirs] = ["", ours, theirs].map(|m| {
        if m.is_empty() {
            file("")
        } else {
            file(&format!("  {m}\n"))
        }
    });
    [[&ours, &theirs], [&theirs, &ours]].map(|[o, t]| {
        let merged = merge("a.ts", [&base, o, t], DiffAlgorithm::Histogram);
        matches!(merged, MergeOutcome::Conflict { .. })
    })
}

#[test]
fn a_constant_key_is_the_name_it_holds() {
    for (head, other) in [
        ("const KEY = 'ab';\n", "ab: number;"),
        ("export const KEY = 'ab' as const;\n", "ab: number;"),
        ("const KEY = 1;\n", "1: number;"),
        ("const KEY = 0x1;\n", "'1': number;"),
        ("const KEY = `ab`;\n", "ab: number;"),
        (
            "const KEY = 'ab';\ntype KEY = typeof KEY;\nf(KEY, o[KEY]);\n",
            "'ab': number;",
        ),
    ] {
        assert_eq!(keyed(head, "[KEY]: string;", other), [true; 2], "{head}");
    }
}

#[test]
fn what_is_around_a_constants_value_does_not_change_its_name() {
    for (value, name) in [
        (": string = 'ab'", "ab"),
        (": 'ab' = 'ab'", "ab"),
        (" = 'ab' satisfies string", "ab"),
        (" = 'ab' as string", "ab"),
        (" = <const>'ab'", "ab"),
        (" = ('ab' as const)", "ab"),
        (" = 'ab'!", "ab"),
        (": number = -1", "'-1'"),
        (" = (-1)", "'-1'"),
        (" = (-1 as const) satisfies number", "'-1'"),
        (" = /* one */ (1 /* c */)", "1"),
    ] {
        let head = format!("const KEY{value};\n");
        let other = format!("{name}: number;");
        assert_eq!(keyed(&head, "[KEY]: string;", &other), [true; 2], "{head}");
        assert_eq!(
            keyed(&head, "[KEY]: string;", "cd: number;"),
            [false; 2],
            "{head}"
        );
        // In a class, as the ticket has it.
        let file = |first: &str, last: &str| {
            format!(
                "{head}class A {{\n  first = 0;\n{first}  mid = 0;\n  mid2 = 0;\n  last = 0;\n{last}}}\n"
            )
        };
        let base = file("", "");
        let ours = file("  [KEY] = 0;\n", "");
        let theirs = file("", &format!("  [{name}] = 0;\n").replace("[ab]", "ab"));
        for [o, t] in [[&ours, &theirs], [&theirs, &ours]] {
            let merged = merge("a.ts", [&base, o, t], DiffAlgorithm::Histogram);
            assert!(matches!(merged, MergeOutcome::Conflict { .. }), "{head}");
        }
    }
}

#[test]
fn a_key_of_unknown_value_is_compared_as_written() {
    for head in [
        "import { KEY } from './k';\n",
        "let KEY = 'ab';\n",
        "var KEY = 'ab';\n",
        "const KEY = 'ab';\nconst KEY = 'cd';\n",
        "const KEY = 'ab';\nfunction f(KEY: string) {}\n",
        "const KEY = 'ab';\nfunction f() {\n  const { KEY } = o;\n}\n",
        "const KEY = 'ab';\nconst g = KEY => 1;\n",
        "const KEY = 'ab';\nclass KEY {}\n",
        "const KEY = name();\n",
        "const KEY: string = name();\n",
        "const KEY = (name() as 'ab');\n",
        "const KEY = ('ab', x);\n",
        "let KEY: string = 'ab';\n",
        "const KEY = `${ab}`;\n",
    ] {
        assert_eq!(
            keyed(head, "[KEY]: string;", "ab: number;"),
            [false; 2],
            "{head}"
        );
    }
}

#[test]
fn a_constant_key_and_another_name_merge() {
    let head = "const KEY = 'ab';\n";
    assert_eq!(keyed(head, "[KEY]: string;", "cd: number;"), [false; 2]);
}

#[test]
fn a_constant_key_that_is_also_read_is_the_name_it_holds() {
    for used in [
        "export function g(a = KEY) { return a; }",
        "export function g(a?: string, b: string = KEY) { return b; }",
        "export const g = (a: string = KEY) => a;",
        "export function g({ a = KEY }: { a?: string }) { return a; }",
        "export function g([a = KEY]: string[]) { return a; }",
        "export function g({ a: b = KEY }: { a?: string }) { return b; }",
        "for (const c of KEY) { void c; }",
        "for (const c in KEY) { void c; }",
        "export function g(): never { throw KEY; }",
        "export function* g() { yield KEY; }",
        "export async function g() { await KEY; }",
        "export enum E { A = KEY }",
        "export class C { a = KEY; }",
        "let s = ''; s += KEY;",
        "for (let i = 0; i < 1; KEY) { i++; }",
        "export const g = () => (0, KEY);",
        "export const a = <string>KEY;",
    ] {
        let head = format!("const KEY = 'ab';\n{used}\n");
        assert_eq!(
            keyed(&head, "[KEY]: string;", "ab: number;"),
            [true; 2],
            "{used}"
        );
    }
}

#[test]
fn a_constant_key_that_is_also_bound_is_compared_as_written() {
    for bound in [
        "export function g(KEY = 1) { return KEY; }",
        "export function g(KEY?: number) { return KEY; }",
        "export function g({ a: KEY = 1 }: { a?: number }) { return KEY; }",
        "export function g({ KEY = 1 }: { KEY?: number }) { return KEY; }",
        "export function g([KEY = 1]: number[]) { return KEY; }",
        "for (const KEY of a) { void KEY; }",
        "for (const KEY in a) { void KEY; }",
        "for (KEY of a) {}",
        "for (KEY in a) {}",
    ] {
        let head = format!("const KEY = 'ab';\n{bound}\n");
        assert_eq!(
            keyed(&head, "[KEY]: string;", "ab: number;"),
            [false; 2],
            "{bound}"
        );
    }
}
