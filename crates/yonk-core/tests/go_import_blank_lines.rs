//! Blank lines between the import groups of a Go file (bead `yonk-o7mk7`):
//! where git merges the import block cleanly, Yonk puts them where git does,
//! whichever side is merged first. Where git conflicts, every import goes to the
//! group its side gave it, again in both side orders (bead `yonk-h5t3c`).

use std::path::Path;
use yonk_core::imports::merge_imports;
use yonk_core::line::{self, DiffAlgorithm, Labels, LineMerge};
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

const TAIL: &str = "\nfunc tail() int {\n\treturn 1\n}\n";
/// A function one side adds. Without it no definition is added or removed, and
/// `merge_files` returns git's clean merge before it looks at the imports.
const ADDED: &str = "\nfunc added() int {\n\treturn 2\n}\n";

fn merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    match merge_files(
        Path::new("x.go"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
    {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// The line merge `git merge` does.
fn git(base: &str, ours: &str, theirs: &str) -> LineMerge {
    let opts = line::MergeOptions {
        diff_algorithm: DiffAlgorithm::Histogram,
        ..Default::default()
    };
    line::merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts)
}

/// A file whose import group has these lines; an empty one is a blank line.
fn file(lines: &[&str]) -> String {
    let mut text = String::from("package tests\n\nimport (\n");
    for line in lines {
        if !line.is_empty() {
            text.push('\t');
            text.push_str(line);
        }
        text.push('\n');
    }
    text + ")\n" + TAIL
}

/// The import block of [`file`]'s result.
fn block(file: &str) -> &str {
    file.strip_suffix(TAIL).unwrap()
}

/// The import lines, sorted: what is imported, whatever the layout.
fn imported(file: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = file.lines().filter(|l| l.contains('"')).collect();
    lines.sort_unstable();
    lines
}

/// Git merges cleanly to `want`, and so does Yonk, in both side orders: the
/// import block alone, and the whole file when `two` also adds a function.
fn assert_like_git(name: &str, base: &str, one: &str, two: &str, want: &str) {
    let [two_added, want_added] = [two, want].map(|f| f.to_owned() + ADDED);
    for (way, [o, t], [fo, ft]) in [
        ("1-2", [one, two], [one, &two_added]),
        ("2-1", [two, one], [&two_added, one]),
    ] {
        let line = git(base, fo, ft);
        assert!(line.is_clean(), "{name}, {way}: git conflicts");
        assert_eq!(line.text, want_added, "{name}, {way}: git");
        let merged = merge(base, fo, ft).unwrap_or_else(|| panic!("{name}, {way}: conflict"));
        assert_eq!(imported(&merged), imported(want), "{name}, {way}: imports");
        assert_eq!(merged, want_added, "{name}, {way}: file");
        let set = merge_imports(Language::Go, block(base), block(o), block(t), [base, o, t]);
        assert_eq!(set.as_deref(), Some(block(want)), "{name}, {way}: block");
    }
}

/// `tests/pause_workflow_execution_test.go` of temporalio/temporal, the real
/// pair `a1d8c7249e`: one PR replaces the first import after the blank line,
/// the other adds two imports below it.
#[test]
fn temporal_pause_workflow_test() {
    let imports = |uuid: &str, common: &str, query: &str| {
        file(&[])
            .replace(
                "import (\n",
                &format!(
                    r#"import (
	"context"
	"strings"
	"testing"
	"time"

	"github.com/{uuid}/uuid"
	"github.com/stretchr/testify/assert"
	"github.com/stretchr/testify/require"
	"github.com/stretchr/testify/suite"
{common}	enumspb "go.temporal.io/api/enums/v1"
{query}	"go.temporal.io/api/serviceerror"
	"go.temporal.io/api/workflowservice/v1"
	sdkclient "go.temporal.io/sdk/client"
	"go.temporal.io/sdk/workflow"
	"go.temporal.io/server/common/dynamicconfig"
	"go.temporal.io/server/tests/testcore"
"#
                ),
            )
    };
    let common = "\tcommonpb \"go.temporal.io/api/common/v1\"\n";
    let query = "\tquerypb \"go.temporal.io/api/query/v1\"\n";
    assert_like_git(
        "temporal",
        &imports("pborman", "", ""),
        &imports("google", "", ""),
        &imports("pborman", common, query),
        &imports("google", common, query),
    );
}

const A: &str = "\"a\"";
const B: &str = "\"b\"";
const C: &str = "\"x.org/c\"";
const D: &str = "\"x.org/d\"";
const E: &str = "\"x.org/e\"";
const F: &str = "\"x.org/f\"";
/// What the other side adds, near the end of the last group.
const NEW: &str = "\"x.org/ee\"";

#[test]
fn blank_line_stays_where_git_has_it() {
    let base = file(&[A, B, "", C, D, E, F]);
    let two = file(&[A, B, "", C, D, E, NEW, F]);
    let cases: &[(&str, &[&str], &[&str])] = &[
        (
            "import moved across the blank line",
            &[A, "", B, C, D, E, F],
            &[A, "", B, C, D, E, NEW, F],
        ),
        (
            "import added just before the blank line",
            &[A, B, "\"bb\"", "", C, D, E, F],
            &[A, B, "\"bb\"", "", C, D, E, NEW, F],
        ),
        (
            "import added just after the blank line",
            &[A, B, "", "\"x.org/b\"", C, D, E, F],
            &[A, B, "", "\"x.org/b\"", C, D, E, NEW, F],
        ),
        (
            "last import of the first group removed",
            &[A, "", C, D, E, F],
            &[A, "", C, D, E, NEW, F],
        ),
    ];
    for (name, one, want) in cases {
        assert_like_git(name, &base, &file(one), &two, &file(want));
    }
}

/// Git's layout is only ever used for a merge that was already accepted.
#[test]
fn unsafe_merges_are_still_refused() {
    let base = file(&[A, B, "", C, D, E, F]);
    let aliased = |alias: &str| file(&[A, B, "", &format!("{alias} {C}"), D, E, F]);
    let new_use = file(&[A, B, "", C, D, E, NEW, F]) + "\nfunc use() {\n\tb.Run()\n}\n";
    let cases = [
        ("aliased differently", aliased("one"), aliased("two")),
        (
            "dropped here, used in new code there",
            file(&[A, "", C, D, E, F]),
            new_use,
        ),
    ];
    for (name, one, two) in &cases {
        for (o, t) in [(one, two), (two, one)] {
            let [b, ob, tb] = [&base, o, t].map(|f| &f[..f.find(TAIL).unwrap()]);
            let set = merge_imports(Language::Go, b, ob, tb, [&base, o, t]);
            assert_eq!(set, None, "{name}");
        }
    }
}

/// Where git conflicts there is no layout to follow: the set merge stands.
#[test]
fn set_merge_stands_where_git_conflicts() {
    let base = file(&[A, B, "", C, D]);
    let one = file(&[A, B, "", C, D, E]);
    let two = file(&[A, B, "", C, D, F]);
    let want = file(&[A, B, "", C, D, E, F]);
    for (o, t) in [(&one, &two), (&two, &one)] {
        assert!(!git(&base, o, t).is_clean());
        assert_eq!(merge(&base, o, t).as_deref(), Some(want.as_str()));
    }
}

/// The import block of a [`file`] with these lines.
fn lines_block(lines: &[&str]) -> String {
    block(&file(lines)).to_owned()
}

/// The set merge of three import blocks alone.
fn set_merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let files = [base, ours, theirs];
    merge_imports(Language::Go, base, ours, theirs, files)
}

/// The imports of every group of a block, each group sorted. A blank line or a
/// comment ends a group.
fn grouped(block: &str) -> Vec<Vec<&str>> {
    let inner = block.split_once("import (\n").unwrap().1;
    let inner = inner.strip_suffix(")\n").unwrap();
    let mut groups = vec![Vec::new()];
    for line in inner.lines().map(str::trim) {
        if line.contains('"') {
            groups.last_mut().unwrap().push(line);
        } else {
            groups.push(Vec::new());
        }
    }
    for group in &mut groups {
        group.sort_unstable();
    }
    groups
}

const X: &str = "\"x.org/cx\"";
const Y: &str = "\"x.org/cy\"";
const BB: &str = "\"bb\"";
const NOTE: &str = "// c";

/// One git conflict: the lines of base, of the two sides and of the result.
struct Conflict<'a> {
    name: &'a str,
    base: &'a [&'a str],
    sides: [&'a [&'a str]; 2],
    want: &'a [&'a str],
    /// Every version is sorted, so the result is too, byte for byte.
    sorted: bool,
}

#[test]
fn imports_keep_their_group_where_git_conflicts() {
    let cases = [
        Conflict {
            name: "both add below the blank line",
            base: &[A, B, "", C, D],
            sides: [&[A, B, "", X, C, D], &[A, B, "", Y, C, D]],
            want: &[A, B, "", X, Y, C, D],
            sorted: false,
        },
        Conflict {
            name: "replaced below the blank line, added there",
            base: &[A, B, "", C, D],
            sides: [&[A, B, "", X, D], &[A, B, "", Y, C, D]],
            want: &[A, B, "", X, Y, D],
            sorted: false,
        },
        Conflict {
            name: "moved across the blank line, added above it",
            base: &[A, B, "", C, D],
            sides: [&[A, "", B, C, D], &[A, B, BB, "", C, D]],
            want: &[A, BB, "", B, C, D],
            sorted: true,
        },
        Conflict {
            name: "moved to different groups",
            base: &[A, "", B, C, "", D],
            sides: [&[A, B, "", C, "", D], &[A, "", C, "", B, D]],
            want: &[A, B, "", C, "", D],
            sorted: true,
        },
        Conflict {
            name: "no imports in base",
            base: &[],
            sides: [&[A, "", X, C], &[A, "", Y, C]],
            want: &[A, "", X, Y, C],
            sorted: false,
        },
        Conflict {
            name: "added below a comment",
            base: &[A, "", NOTE, C],
            sides: [&[A, "", NOTE, X, C], &[A, "", NOTE, Y, C]],
            want: &[A, "", NOTE, X, Y, C],
            sorted: false,
        },
        Conflict {
            name: "first group emptied",
            base: &[A, B, "", C],
            sides: [&[B, "", C], &[A, "", X, C]],
            want: &["", X, C],
            sorted: false,
        },
    ];
    for case in &cases {
        let base = lines_block(case.base);
        let [one, two] = case.sides.map(lines_block);
        let want = lines_block(case.want);
        for (way, o, t) in [("1-2", &one, &two), ("2-1", &two, &one)] {
            let name = format!("{}, {way}", case.name);
            assert!(!git(&base, o, t).is_clean(), "{name}: git is clean");
            let merged = set_merge(&base, o, t).unwrap_or_else(|| panic!("{name}: refused"));
            assert_eq!(grouped(&merged), grouped(&want), "{name}: {merged}");
            if case.sorted {
                assert_eq!(merged, want, "{name}");
            }
        }
    }
}

/// Every pair of edits at the edges of the blank line, in both side orders.
#[test]
fn side_order_never_changes_the_groups() {
    let base_lines: &[&str] = &[A, B, "", C, D];
    // The lines, and whether each group is sorted.
    let variants: &[(&[&str], bool)] = &[
        (&[A, B, "", D], true),
        (&[A, "", C, D], true),
        (&[A, B, BB, "", C, D], true),
        (&[A, B, "\"bc\"", "", C, D], true),
        (&[A, "\"bd\"", "", C, D], true),
        (&[A, B, "", "\"x.org/a\"", C, D], true),
        (&[A, B, "", "\"x.org/b\"", D], true),
        (&[A, B, "", X, C, D], false),
        (&[A, B, "", Y, C, D], false),
        (&[A, "", B, C, D], true),
        (&[A, B, C, "", D], true),
        (&[C, A, B, "", D], false),
        (&[B, "", A, C, D], true),
    ];
    let base = lines_block(base_lines);
    let group_of = |block: &str, import: &str| {
        let groups = grouped(block);
        groups.iter().position(|group| group.contains(&import))
    };
    let mut checked = 0;
    for (i, (one, one_sorted)) in variants.iter().enumerate() {
        for (two, two_sorted) in &variants[i + 1..] {
            let name = format!("{one:?} and {two:?}");
            let [one, two] = [one, two].map(|lines| lines_block(lines));
            let [there, back] = [(&one, &two), (&two, &one)].map(|(o, t)| set_merge(&base, o, t));
            assert_eq!(there.is_some(), back.is_some(), "{name}");
            let (Some(there), Some(back)) = (there, back) else {
                continue;
            };
            let conflicts = [(&one, &two), (&two, &one)].map(|(o, t)| !git(&base, o, t).is_clean());
            if conflicts != [true, true] {
                continue;
            }
            checked += 1;
            assert_eq!(grouped(&there), grouped(&back), "{name}");
            if *one_sorted && *two_sorted {
                assert_eq!(there, back, "{name}");
            }
            for (n, group) in grouped(&there).iter().enumerate() {
                for import in group {
                    let given = [&one, &two].map(|side| group_of(side, import));
                    assert!(given.contains(&Some(n)), "{name}: {import} in group {n}");
                }
            }
        }
    }
    assert!(checked >= 20, "only {checked} pairs conflict in git");
}

/// An import goes directly below a comment only if a side has it there: cgo
/// reads the comment above `import "C"`.
#[test]
fn cgo_preamble_stays_above_its_import() {
    let text = |above: &str, below: &str| {
        format!(
            "package a\n\nimport \"os\"\n{above}\n// #include <stdio.h>\nimport \"C\"\n{below}"
        )
    };
    let base = text("", "");
    let one = text("import \"a.org/x\"\n", "import \"a.org/p\"\n");
    let two = text("import \"a.org/y\"\n", "import \"a.org/q\"\n");
    for (o, t) in [(&one, &two), (&two, &one)] {
        assert!(!git(&base, o, t).is_clean());
        let merged = set_merge(&base, o, t).unwrap();
        assert!(
            merged.contains("// #include <stdio.h>\nimport \"C\"\n"),
            "{merged}"
        );
        let (above, below) = merged.split_once("// #include").unwrap();
        for (part, imports) in [(above, ["x", "y"]), (below, ["p", "q"])] {
            for i in imports {
                assert!(part.contains(&format!("a.org/{i}\"")), "{merged}");
            }
        }
    }
}

/// Placing by group never accepts what the set merge refuses.
#[test]
fn unsafe_merges_are_still_refused_where_git_conflicts() {
    let base = lines_block(&[A, B, "", C, D]);
    let side = |alias: &str, new| lines_block(&[A, B, "", new, &format!("{alias} {C}"), D]);
    let (one, two) = (side("one", X), side("two", Y));
    for (o, t) in [(&one, &two), (&two, &one)] {
        assert!(!git(&base, o, t).is_clean());
        assert_eq!(set_merge(&base, o, t), None);
    }
}
