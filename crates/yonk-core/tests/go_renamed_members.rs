//! One member added by both sides to a Go type that a side also renames, in a
//! file that conflicts elsewhere (bead yonk-9wcb3).

use std::path::Path;
use yonk_core::line::{ConflictStyle, DiffAlgorithm};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with both diffs and both conflict styles, and
/// check each conflicted result; a clean one fails.
fn each_conflict(name: &str, texts: [&str; 3], check: impl Fn(&str, &str, &str, usize)) {
    let [base, ours, theirs] = texts;
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for style in [ConflictStyle::Merge, ConflictStyle::Diff3] {
            for (order, o, t) in [("as is", ours, theirs), ("swapped", theirs, ours)] {
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                opts.line.style = style;
                let how = format!("{name} ({order}, {diff:?}, {style:?})");
                let got = merge_files(Path::new("a.go"), base, o, t, &opts).expect("no error");
                let MergeOutcome::Conflict { merged, conflicts } = got else {
                    panic!("{how} merges clean");
                };
                assert!(conflicts > 0, "{how}");
                let (inside, outside) = split(&merged);
                check(&format!("{how}:\n{merged}"), &inside, &outside, conflicts);
            }
        }
    }
}

/// The lines of `merged` inside its conflicts (base's too), and the others.
fn split(merged: &str) -> (String, String) {
    let (mut inside, mut outside) = (String::new(), String::new());
    let mut open = false;
    for line in merged.split_inclusive('\n') {
        if line.starts_with("<<<<<<<") {
            open = true;
        } else if line.starts_with(">>>>>>>") {
            open = false;
        } else if open {
            inside.push_str(line);
        } else {
            outside.push_str(line);
        }
    }
    (inside, outside)
}

/// Every part of `parts` is in a conflict and nowhere else.
fn assert_inside(name: &str, texts: [&str; 3], parts: &[&str]) {
    each_conflict(name, texts, |how, inside, outside, _| {
        for part in parts {
            assert!(inside.contains(part), "no {part} in a conflict, {how}");
            assert!(!outside.contains(part), "{part} in no conflict, {how}");
        }
    });
}

/// What a type is made of: its keyword, four members, and a way to declare
/// the members `New` and `Other` with the types of either side.
struct Kind {
    keyword: &'static str,
    members: [&'static str; 4],
    ours: &'static str,
    theirs: &'static str,
    other: &'static str,
}

const KINDS: [Kind; 2] = [
    Kind {
        keyword: "interface",
        members: ["B() int", "C() int", "D() int", "E() int"],
        ours: "New(id int) error",
        theirs: "New(name string) error",
        other: "Other(name string) error",
    },
    Kind {
        keyword: "struct",
        members: ["B int", "C int", "D int", "E int"],
        ours: "New int",
        theirs: "New string",
        other: "Other string",
    },
];

/// How the type is declared: `@` is its name, `%` its keyword and `$` its
/// members.
const PLAIN: &str = "type @ % {\n$}\n";
const GROUP: &str = "type (\n\t@ % {\n$\t}\n\n\tZ int\n)\n";

impl Kind {
    /// The type `name`, with `first` before its members and `last` after.
    fn declare(&self, shell: &str, name: &str, first: &str, last: &str) -> String {
        let members: String = std::iter::once(first)
            .chain(self.members)
            .chain([last])
            .filter(|m| !m.is_empty())
            .map(|m| format!("\t{m}\n"))
            .collect();
        shell
            .replace('@', name)
            .replace('%', self.keyword)
            .replace('$', &members)
    }

    /// Base, a side that renames `S` to `T` and adds `first`, and a side that
    /// adds `last`; each with its own `rest` of the file.
    fn versions(&self, shell: &str, [first, last]: [&str; 2], rest: [&str; 3]) -> [String; 3] {
        let types = [
            self.declare(shell, "S", "", ""),
            self.declare(shell, "T", first, ""),
            self.declare(shell, "S", "", last),
        ];
        let mut rest = rest.into_iter();
        types.map(|decl| format!("package p\n\n{decl}\n{}", rest.next().unwrap()))
    }
}

/// The same function, returning something else in every version.
const RETURNS: [&str; 3] = [
    "func F() int {\n\treturn 1\n}\n",
    "func F() int {\n\treturn 2\n}\n",
    "func F() int {\n\treturn 3\n}\n",
];

fn refs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

#[test]
fn a_member_both_sides_added_is_in_a_conflict() {
    for kind in &KINDS {
        for (shell_name, shell) in [("plain", PLAIN), ("group", GROUP)] {
            let name = format!("{} {shell_name}", kind.keyword);
            let texts = kind.versions(shell, [kind.ours, kind.theirs], RETURNS);
            let parts = [kind.ours, kind.theirs, "return 2", "return 3"];
            assert_inside(&name, refs(&texts), &parts);
            let crlf = texts.map(|t| t.replace('\n', "\r\n"));
            assert_inside(&format!("{name}, CRLF"), refs(&crlf), &parts);
            // The same line at two places.
            let texts = kind.versions(shell, [kind.ours, kind.ours], RETURNS);
            let parts = [kind.ours, "return 2", "return 3"];
            assert_inside(&format!("{name}, same line"), refs(&texts), &parts);
        }
    }
}

#[test]
fn a_field_declared_beside_others_is_in_a_conflict() {
    for added in [["A, New int", "New string"], ["New int", "A, New string"]] {
        let texts = KINDS[1].versions(PLAIN, added, RETURNS);
        let parts = [added[0], added[1], "return 2", "return 3"];
        assert_inside(&added.join(" / "), refs(&texts), &parts);
    }
}

#[test]
fn both_sides_rename_the_type() {
    for kind in &KINDS {
        let mut texts = kind.versions(PLAIN, [kind.ours, kind.theirs], RETURNS);
        texts[2] = texts[2].replace("type S ", "type U ");
        let parts = [kind.ours, kind.theirs, "return 2", "return 3"];
        assert_inside(kind.keyword, refs(&texts), &parts);
    }
}

/// Files that the line merge decides.
#[test]
fn a_line_merge_that_conflicts_elsewhere() {
    const F: &str = "func F() int {\n\treturn 1\n}\n";
    let added = [
        F.to_owned(),
        format!("{F}\nfunc G() int {{\n\treturn 2\n}}\n"),
        format!("{F}\nfunc H() int {{\n\treturn 3\n}}\n"),
    ];
    let reordered = [
        "var _ = a\nvar _ = b\nvar _ = c\n\nvar x = 1\n",
        "var _ = c\nvar _ = a\nvar _ = b\n\nvar x = 2\n",
        "var _ = b\nvar _ = a\nvar _ = c\n\nvar x = 3\n",
    ];
    for kind in &KINDS {
        for (name, rest, parts) in [
            ("added", refs(&added), ["return 2", "return 3"]),
            ("reordered", reordered, ["x = 2", "x = 3"]),
        ] {
            let texts = kind.versions(PLAIN, [kind.ours, kind.theirs], rest);
            let name = format!("{} {name}", kind.keyword);
            let [two, three] = parts;
            assert_inside(&name, refs(&texts), &[kind.ours, kind.theirs, two, three]);
        }
    }
}

#[test]
fn other_members_merge_clean_inside_the_renamed_type() {
    for kind in &KINDS {
        let texts = kind.versions(PLAIN, [kind.ours, kind.other], RETURNS);
        each_conflict(kind.keyword, refs(&texts), |how, inside, outside, conflicts| {
            assert_eq!(conflicts, 1, "{how}");
            let body = outside
                .split_once(&format!("type T {} {{\n", kind.keyword))
                .and_then(|(_, rest)| rest.split_once("}\n"))
                .unwrap_or_else(|| panic!("no T, {how}"))
                .0;
            let mut got: Vec<&str> = body.lines().map(str::trim).collect();
            let mut want = [&kind.members[..], &[kind.ours, kind.other]].concat();
            got.sort_unstable();
            want.sort_unstable();
            assert_eq!(got, want, "{how}");
            assert!(inside.contains("return 2") && inside.contains("return 3"), "{how}");
        });
    }
}

#[test]
fn a_repeat_of_the_inputs_adds_no_conflict() {
    for kind in &KINDS {
        let twice = |shell: &str| shell.replace('$', &format!("\t{0}\n$\t{0}\n", kind.ours));
        let repeated = format!("\n{}", kind.declare(&twice(PLAIN), "Old", "", ""));
        let once = format!("\n{}", kind.declare(PLAIN, "Old", kind.ours, ""));
        // In the renamed type, in every version.
        let in_type = kind.versions(&twice(PLAIN), ["", kind.other], RETURNS);
        // In another type, in every version and in one side only.
        let mut in_all = kind.versions(PLAIN, [kind.ours, kind.other], RETURNS);
        let mut in_one = in_all.clone();
        for (i, text) in in_all.iter_mut().enumerate() {
            text.push_str(&repeated);
            in_one[i].push_str(if i == 1 { &repeated } else { &once });
        }
        for (name, texts) in [("type", in_type), ("all", in_all), ("one", in_one)] {
            let name = format!("{} {name}", kind.keyword);
            each_conflict(&name, refs(&texts), |how, inside, outside, conflicts| {
                assert_eq!(conflicts, 1, "{how}");
                assert!(inside.contains("return 2") && !inside.contains("New"), "{how}");
                assert!(outside.contains("type T "), "{how}");
            });
        }
    }
}

/// Base repeats a member, one side removes the repeat, and both rename the
/// type, so one side's type conflicts whole. `F` changed on one side only.
#[test]
fn a_repeat_one_side_removed_adds_no_conflict() {
    for kind in &KINDS {
        let member = kind.members[0];
        let ty = |name: &str, last: &str| kind.declare(PLAIN, name, "", last);
        let texts = [
            format!("package p\n\n{}\n{}", ty("S", member), RETURNS[0]),
            format!("package p\n\n{}\n{}", ty("T", member), RETURNS[0]),
            format!("package p\n\n{}\n{}", ty("U", ""), RETURNS[2]),
        ];
        each_conflict(kind.keyword, refs(&texts), |how, inside, outside, _| {
            assert!(outside.contains("return 3"), "{how}");
            assert!(!inside.contains("return"), "{how}");
        });
    }
}
