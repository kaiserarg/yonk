//! One side renames a class, the other changes its members: what git merges
//! clean and right stays clean, and edits that clash still conflict.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

const TS: &str = "\
/** A. */
class A {
  f() {
  }
}

class B {
  g() {
  }
}
";

/// A field the renaming side also edits, and a class in the class: enough
/// for git's line merge to decide.
const CSHARP: &str = "\
namespace N
{
    /// <summary>Holds the cells.</summary>
    public class A : D
    {
        private Box<Old> panels;

        private void Load()
        {
        }

        private class Cell : E
        {
            protected void Update()
            {
                first();
                second();
                third();
            }
        }
    }
}
";

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// `text` with each `(from, to)` replaced; every `from` must be in it.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert!(text.contains(from), "{from:?} is not in\n{text}");
        text.replace(from, to)
    })
}

/// The comment still names the class by its old name, which must not make
/// the renamed class look like another one.
#[test]
fn a_member_added_to_a_class_whose_comment_keeps_its_old_name() {
    let rename = ("class A", "class Renamed");
    let add = ("  f() {\n  }\n", "  f() {\n  }\n  f2() {\n  }\n");
    let want = edit(TS, &[rename, add]);
    let (ours, theirs) = (edit(TS, &[rename]), edit(TS, &[add]));
    for got in merge("a.ts", TS, &ours, &theirs) {
        assert_eq!(got.as_deref(), Some(want.as_str()));
    }
}

#[test]
fn a_member_deleted_by_the_rename_and_edited_by_the_other_side_conflicts() {
    let member = "  f() {\n    one();\n    two();\n  }\n";
    let base = edit(TS, &[("  f() {\n  }\n", member)]);
    let ours = edit(&base, &[("class A", "class Renamed"), (member, "")]);
    let theirs = edit(&base, &[("one()", "one(1)")]);
    assert_eq!(merge("a.ts", &base, &ours, &theirs), [None, None]);
}

/// Cut from ppy/osu 9860bba2f3fc, `PlayerPanelOverlay.cs`.
#[test]
fn a_member_both_sides_edit_in_a_renamed_class() {
    let rename = [("class A", "class B"), ("<Old>", "<New>")];
    let [first, third] = [("first()", "first(1)"), ("third()", "third(3)")];
    let renamed = edit(CSHARP, &[rename[0], rename[1], first]);
    let want = edit(&renamed, &[third]);
    for got in merge("A.cs", CSHARP, &renamed, &edit(CSHARP, &[third])) {
        assert_eq!(got.as_deref(), Some(want.as_str()));
    }
    // Two edits of one line.
    let other = edit(CSHARP, &[("first()", "first(2)")]);
    assert_eq!(merge("A.cs", CSHARP, &renamed, &other), [None, None]);
}
