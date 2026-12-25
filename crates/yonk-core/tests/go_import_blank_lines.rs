//! Blank lines between the import groups of a Go file (bead `yonk-o7mk7`):
//! where git merges the import block cleanly, Yonk puts them where git does,
//! whichever side is merged first.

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
