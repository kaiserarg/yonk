//! C# code that one side carried between a type and the top-level statements
//! (it deleted or added the line `class A` alone, so that the braces are a
//! block of the statements without it), while the other side moved or deleted
//! a part of it. The part is a member in one version and text of the
//! statements in another, so it stood in the merged file twice.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const BASE: &str = "using System;

var path = args[0];
Run(path);

void Run(string p)
{
    Console.WriteLine(p);
}

string Twice(string p)
{
    return p + p;
}

class A
{
    void F() { }

    void G()
    {
        Go();
    }
}

class B
{
    int x;

    int H()
    {
        return x;
    }
}
";
const G: &str = "\n    void G()\n    {\n        Go();\n    }\n";
const TOP_G: &str = "void G()\n{\n    Go();\n}\n\n";
const TWICE: &str = "string Twice(string p)\n{\n    return p + p;\n}\n\n";
const IN_CLASS: &str =
    "class T\n{\n    static string Twice(string p)\n    {\n        return p + p;\n    }\n}\n\n";
const H: &str = "    int H()\n";

/// `src` with `old`, which it holds once, replaced.
fn edit(src: &str, old: &str, new: &str) -> String {
    assert_eq!(src.matches(old).count(), 1, "{old:?} in {src}");
    src.replace(old, new)
}

/// Merges in both side orders, with both diffs and both line endings: each
/// must be clean with `want`, or conflict if that is `None`.
fn check(name: &str, [base, ours, theirs]: [&str; 3], want: Option<&str>) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for [ours, theirs] in [[ours, theirs], [theirs, ours]] {
            for end in ["\n", "\r\n"] {
                let to = |s: &str| s.replace('\n', end);
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let path = Path::new("Program.cs");
                let got = merge_files(path, &to(base), &to(ours), &to(theirs), &opts);
                let got = match got.expect("merge never errors") {
                    MergeOutcome::Clean(text) => Some(text),
                    MergeOutcome::Conflict { .. } => None,
                };
                assert_eq!(got, want.map(to), "{name}, {diff:?}, {end:?}");
            }
        }
    }
}

/// Both sides add a member to `B` at one place: git conflicts there, so its
/// text can't be the answer, and the entities merge.
fn beside(ours: &str, theirs: &str) -> [String; 2] {
    [
        edit(ours, H, &format!("    void P() {{ }}\n\n{H}")),
        edit(theirs, H, &format!("    void Q() {{ }}\n\n{H}")),
    ]
}

#[test]
fn a_member_moved_out_of_a_dissolved_type_is_never_doubled() {
    let moved = edit(&edit(BASE, G, ""), "void Run(", &format!("{TOP_G}void Run("));
    let dissolved = edit(BASE, "class A\n", "");
    // Git's text has it once.
    let want = edit(&moved, "class A\n", "");
    check("git is clean", [BASE, &moved, &dissolved], Some(&want));
    let [ours, theirs] = beside(&moved, &dissolved);
    check("git conflicts", [BASE, &ours, &theirs], None);
}

#[test]
fn code_wrapped_in_a_type_that_the_other_side_took_away_conflicts() {
    // The other way round: the line `class A` is added.
    let block = edit(BASE, "class A\n", "");
    let braces = format!("{{\n    void F() {{ }}\n{G}}}\n\n");
    let moved = edit(&block, &braces, "");
    let moved = edit(&moved, "void Run(", &format!("{TOP_G}void Run("));
    let [ours, theirs] = beside(&moved, BASE);
    check("block", [&block, &ours, &theirs], None);
    // A function one side put into a class and the other deleted.
    let wrapped = edit(BASE, TWICE, IN_CLASS);
    let deleted = edit(BASE, TWICE, "");
    check("function", [BASE, &wrapped, &deleted], None);
}

#[test]
fn code_carried_beside_other_edits_still_merges() {
    let wrapped = edit(BASE, TWICE, IN_CLASS);
    let added = edit(BASE, "Run(path);\n", "Run(path);\nRun(path + path);\n");
    let [ours, theirs] = beside(&wrapped, &added);
    let want = edit(&ours, "Run(path);\n", "Run(path);\nRun(path + path);\n");
    let want = edit(&want, "    void P() { }\n", "    void P() { }\n\n    void Q() { }\n");
    let opts = MergeOptions::default();
    let got = merge_files(Path::new("Program.cs"), BASE, &ours, &theirs, &opts);
    assert_eq!(got.expect("merge never errors"), MergeOutcome::Clean(want));
}
