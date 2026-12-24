//! One side drops or renames a parameter while the other adds a use of it
//! further down the body: git merges it clean and so does Yonk, on purpose.
//! `yonk check` then reports the lost name exactly once (bead yonk-cvzbv).
//! Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check, Finding, FindingKind, MergeSide};
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

/// A function `f(a, b)` whose body is five calls.
#[derive(Clone, Copy, Debug)]
struct Shape {
    path: &'static str,
    /// The header as base has it, with `b` dropped, and with `b` renamed.
    header: &'static str,
    dropped: &'static str,
    renamed: &'static str,
    indent: &'static str,
    /// What ends a statement, and what ends the function.
    end: &'static str,
    close: &'static str,
    comment: &'static str,
    /// A statement that declares a local `b`.
    local: &'static str,
}

const TS: Shape = Shape {
    path: "x.ts",
    header: "function f(a: number, b: number) {\n",
    dropped: "function f(a: number) {\n",
    renamed: "function f(a: number, c: number) {\n",
    indent: "  ",
    end: ";",
    close: "}\n",
    comment: "//",
    local: "const b = five()",
};

const PY: Shape = Shape {
    path: "x.py",
    header: "def f(a, b):\n",
    dropped: "def f(a):\n",
    renamed: "def f(a, c):\n",
    indent: "    ",
    end: "",
    close: "",
    comment: "#",
    local: "b = five()",
};

const GO: Shape = Shape {
    path: "x.go",
    header: "package p\n\nfunc f(a int, b int) {\n",
    dropped: "package p\n\nfunc f(a int) {\n",
    renamed: "package p\n\nfunc f(a int, c int) {\n",
    indent: "\t",
    end: "",
    close: "}\n",
    comment: "//",
    local: "b := five()",
};

/// Go with one parameter a line.
const GO_LINES: Shape = Shape {
    header: "package p\n\nfunc f(\n\ta int,\n\tb int,\n) {\n",
    dropped: "package p\n\nfunc f(\n\ta int,\n) {\n",
    renamed: "package p\n\nfunc f(\n\ta int,\n\tc int,\n) {\n",
    ..GO
};

const SHAPES: [Shape; 4] = [TS, PY, GO, GO_LINES];

impl Shape {
    /// The file with `header`, and `added` as the middle of the body.
    fn file(&self, header: &str, added: &[&str]) -> String {
        let calls = ["one(a)", "two()", "three()", "four()", "five()"];
        let (before, after) = calls.split_at(3);
        let mut s = header.to_owned();
        for line in before.iter().chain(added).chain(after) {
            s += &format!("{}{line}{}\n", self.indent, self.end);
        }
        s + self.close
    }

    /// The breaks reported in the merge of `lost` (the new header) and
    /// `added`, for each side order, with the side that lost `b`.
    fn breaks(&self, lost: &str, added: &[&str]) -> [(MergeSide, Vec<Finding>); 2] {
        let base = self.file(self.header, &[]);
        let signature = self.file(lost, &[]);
        let body = self.file(self.header, added);
        let want = self.file(lost, added);
        [
            (MergeSide::Ours, &signature, &body),
            (MergeSide::Theirs, &body, &signature),
        ]
        .map(|(side, ours, theirs)| {
            let path = Path::new(self.path);
            let merged = merge_files(path, &base, ours, theirs, &MergeOptions::default());
            assert_eq!(merged.unwrap(), MergeOutcome::Clean(want.clone()));
            let mut found = check(Language::from_path(path).unwrap(), &base, ours, theirs, &want);
            // Both sides edit `f`: that review note is always there.
            found.retain(|f| f.kind != FindingKind::BothEdited);
            (side, found)
        })
    }
}

#[test]
fn a_use_of_a_lost_parameter_is_reported_once() {
    for shape in SHAPES {
        for lost in [shape.dropped, shape.renamed] {
            for (side, found) in shape.breaks(lost, &["log(b)"]) {
                let got: Vec<_> = found
                    .iter()
                    .map(|f| (f.kind, f.symbol.as_str(), f.side))
                    .collect();
                let want = [(FindingKind::BrokenReference, "b", Some(side))];
                assert_eq!(got, want, "{lost}{found:?}");
            }
        }
    }
}

#[test]
fn a_line_that_does_not_read_the_parameter_is_not_reported() {
    for shape in SHAPES {
        let comment = format!("log(a) {} b", shape.comment);
        let controls: [&[&str]; 4] = [
            &["log(\"b\")"],
            &[&comment],
            &["log(a.b)"],
            &[shape.local, "log(b)"],
        ];
        for lost in [shape.dropped, shape.renamed] {
            for added in controls {
                for (side, found) in shape.breaks(lost, added) {
                    assert_eq!(found, [], "{lost}{added:?} {side:?}");
                }
            }
        }
    }
}
