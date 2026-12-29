//! One parameter added by both sides to a Python `def`, or one attribute to a
//! class that one side renames (bead yonk-rb04e), or one field to a class and
//! to a class it extends, with different types (bead yonk-kwoef).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(path: &str, texts: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let [base, ours, theirs] = texts;
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge in both side orders, as `.py` and `.pyi`, with the default diff and
/// with the merge driver's (histogram).
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    for path in ["a.py", "a.pyi"] {
        for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            for (order, texts) in [
                ("as is", [base, ours, theirs]),
                ("swapped", [base, theirs, ours]),
            ] {
                check(
                    &format!("{path}, {order}, {diff:?}"),
                    merge(path, texts, diff),
                );
            }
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

/// `shell` with its `$` line replaced by four entries, `first` before and
/// `last` after them, at the indent of the `$`.
fn fill(shell: &str, four: [&str; 4], first: &str, last: &str) -> String {
    let line = shell.lines().find(|l| l.trim() == "$").expect("a $ line");
    let indent = line.trim_end_matches('$');
    let entries: String = std::iter::once(first)
        .chain(four)
        .chain([last])
        .filter(|entry| !entry.is_empty())
        .map(|entry| format!("{indent}{entry}\n"))
        .collect();
    shell.replacen(&format!("{line}\n"), &entries, 1)
}

const PARAMETERS: [&str; 4] = ["b=0,", "c=0,", "d=0,", "e=0,"];
const ATTRIBUTES: [&str; 4] = ["b = 0", "c = 0", "d = 0", "e = 0"];

/// Where a parameter list can stand.
const DEFS: &[(&str, &str)] = &[
    ("function", "def f(\n    $\n):\n    return 1\n"),
    ("async def", "async def f(\n    $\n):\n    return 1\n"),
    ("method", "class C:\n    def m(\n        $\n    ):\n        return 1\n"),
    (
        "method between members",
        "class C:\n    def a(self):\n        return 0\n\n    @cached\n    def m(\n        $\n    ):\n        return 1\n\n    def z(self):\n        return 5\n",
    ),
    (
        "nested def",
        "def g():\n    def f(\n        $\n    ):\n        return 1\n\n    return f\n",
    ),
];

/// Where a class `S` can stand. The docstring keeps a rename off the line that
/// is added first: changes to adjacent lines conflict anyway.
const CLASSES: &[(&str, &str)] = &[
    ("class", "class S:\n    '''Doc.'''\n\n    $\n"),
    (
        "class with a method",
        "class S:\n    '''Doc.'''\n\n    $\n\n    def m(self):\n        return 1\n",
    ),
    (
        "class in a function",
        "def f():\n    class S:\n        '''Doc.'''\n\n        $\n\n    return 1\n",
    ),
];

const BARE_CLASS: (&str, &str) = ("bare class", "class S:\n    $\n");

fn renamed(text: &str) -> String {
    text.replace("class S:", "class T:")
}

#[test]
fn one_parameter_with_two_defaults_conflicts() {
    for (name, shell) in DEFS {
        let base = fill(shell, PARAMETERS, "", "");
        let ours = fill(shell, PARAMETERS, "n=1,", "");
        let theirs = fill(shell, PARAMETERS, "", "n=2,");
        assert_conflict(name, [&base, &ours, &theirs], &["n=1,", "n=2,"]);
    }
}

#[test]
fn one_attribute_with_two_values_conflicts() {
    for (name, shell) in CLASSES.iter().chain([&BARE_CLASS]) {
        let base = fill(shell, ATTRIBUTES, "", "");
        let ours = fill(shell, ATTRIBUTES, "n = 1", "");
        let theirs = fill(shell, ATTRIBUTES, "", "n = 2");
        let holds = &["n = 1", "n = 2"];
        assert_conflict(name, [&base, &ours, &theirs], holds);
        assert_conflict(name, [&base, &renamed(&ours), &theirs], holds);
        assert_conflict(name, [&base, &ours, &renamed(&theirs)], holds);
    }
}

#[test]
fn different_names_merge_clean() {
    for (name, shell) in DEFS {
        let base = fill(shell, PARAMETERS, "", "");
        let ours = fill(shell, PARAMETERS, "n=1,", "");
        let theirs = fill(shell, PARAMETERS, "", "m=2,");
        let want = fill(shell, PARAMETERS, "n=1,", "m=2,");
        assert_clean(name, [&base, &ours, &theirs], &want);
    }
    for (name, shell) in CLASSES {
        let base = fill(shell, ATTRIBUTES, "", "");
        let ours = fill(shell, ATTRIBUTES, "n = 1", "");
        let theirs = fill(shell, ATTRIBUTES, "", "m = 2");
        let want = fill(shell, ATTRIBUTES, "n = 1", "m = 2");
        assert_clean(name, [&base, &ours, &theirs], &want);
        let want = renamed(&want);
        assert_clean(name, [&base, &renamed(&ours), &theirs], &want);
        assert_clean(name, [&base, &ours, &renamed(&theirs)], &want);
    }
}

#[test]
fn one_name_in_two_lists_merges_clean() {
    for (one, two, four, first, last) in [
        (
            "def f(\n    $\n):\n    return 1\n",
            "\n\ndef g(\n    $\n):\n    return 2\n",
            PARAMETERS,
            "n=1,",
            "n=2,",
        ),
        (
            "class S:\n    $\n",
            "\n\nclass U:\n    $\n",
            ATTRIBUTES,
            "n = 1",
            "n = 2",
        ),
    ] {
        let text = |a: &str, b: &str| [fill(one, four, a, ""), fill(two, four, "", b)].concat();
        let texts = [&*text("", ""), &*text(first, ""), &*text("", last)];
        assert_clean(first, texts, &text(first, last));
    }
}

#[test]
fn one_line_added_by_both_is_never_there_twice() {
    let once = |name: &str, line: &str, texts: [&str; 3]| {
        each_way(texts, |how, got| {
            if let MergeOutcome::Clean(text) = got {
                assert_eq!(text.matches(line).count(), 1, "{name} ({how})\n{text}");
            }
        });
    };
    for (name, shell) in DEFS {
        let base = fill(shell, PARAMETERS, "", "");
        let first = fill(shell, PARAMETERS, "n=1,", "");
        let last = fill(shell, PARAMETERS, "", "n=1,");
        once(name, "n=1,", [&base, &first, &last]);
        assert_clean(name, [&base, &first, &first], &first);
    }
    for (name, shell) in CLASSES {
        let base = fill(shell, ATTRIBUTES, "", "");
        let first = fill(shell, ATTRIBUTES, "n = 1", "");
        let last = fill(shell, ATTRIBUTES, "", "n = 1");
        once(name, "n = 1", [&base, &first, &last]);
        once(name, "n = 1", [&base, &renamed(&first), &last]);
        assert_clean(name, [&base, &first, &first], &first);
    }
}

/// The lists as one input has them twice, each with a function after it.
fn repeating() -> Vec<(&'static str, String, [&'static str; 2])> {
    let mut out = Vec::new();
    for (shells, four, first, last, edits) in [
        (DEFS, PARAMETERS, "n=1,", "n=2,", ["b=0,", "e=0,"]),
        (CLASSES, ATTRIBUTES, "n = 1", "n = 2", ["b = 0", "e = 0"]),
    ] {
        for (name, shell) in shells {
            let text = fill(shell, four, first, last);
            out.push((*name, format!("{text}\n\ndef other():\n    return 7\n"), edits));
        }
    }
    out
}

#[test]
fn a_repeat_of_the_base_adds_no_conflict() {
    for (name, base, [b, e]) in repeating() {
        let ours = base.replace(b, &b.replace('0', "10"));
        let theirs = base.replace(e, &e.replace('0', "20"));
        let want = ours.replace(e, &e.replace('0', "20"));
        assert_clean(name, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn a_repeat_of_one_side_adds_no_conflict() {
    for (name, ours, [b, e]) in repeating() {
        let base: String = ours
            .split_inclusive('\n')
            .filter(|l| !matches!(l.trim(), "n=1," | "n=2," | "n = 1" | "n = 2"))
            .collect();
        assert!(base.contains(b) && base.contains(e) && base != ours);
        let theirs = base.replace("return 7", "return 8");
        let want = ours.replace("return 7", "return 8");
        assert_clean(name, [&base, &ours, &theirs], &want);
    }
}

#[test]
fn names_shared_on_purpose_merge_as_before() {
    for (name, base) in [
        (
            "property and setter",
            "class S:\n    a = 1\n    b = 0\n    c = 0\n    z = 1\n\n    @property\n    def n(self):\n        return self._n\n\n    @n.setter\n    def n(self, v):\n        self._n = v\n",
        ),
        (
            "overloads",
            "class S:\n    a = 1\n    b = 0\n    c = 0\n    z = 1\n\n    @overload\n    def n(self, v: int) -> int: ...\n    @overload\n    def n(self, v: str) -> str: ...\n    def n(self, v):\n        return v\n",
        ),
        (
            "attribute assigned twice",
            "class S:\n    a = 1\n    b = 0\n    n = 0\n    n = wrap(n)\n    c = 0\n    z = 1\n",
        ),
    ] {
        let ours = base.replace("a = 1", "a = 10");
        let theirs = base.replace("z = 1", "z = 10");
        let want = ours.replace("z = 1", "z = 10");
        assert_clean(name, [base, &ours, &theirs], &want);
    }
    // One side adds the setter, the other an attribute.
    let base = "class S:\n    a = 1\n\n    @property\n    def n(self):\n        return self._n\n\n    def z(self):\n        return 1\n";
    let setter = "    @n.setter\n    def n(self, v):\n        self._n = v\n\n";
    let ours = base.replace("    def z", &format!("{setter}    def z"));
    let theirs = base.replace("a = 1\n", "a = 1\n    b = 2\n");
    let want = ours.replace("a = 1\n", "a = 1\n    b = 2\n");
    assert_clean("setter added", [base, &ours, &theirs], &want);
}

#[test]
fn text_that_does_not_parse_is_not_judged() {
    // The broken line keeps every version, and the merge, from parsing.
    let shell = "def f(\n    $\n):\n    return 1\n\n\ndef broken(:\n";
    let base = fill(shell, PARAMETERS, "", "");
    let ours = fill(shell, PARAMETERS, "n=1,", "");
    let theirs = fill(shell, PARAMETERS, "", "n=2,");
    let want = fill(shell, PARAMETERS, "n=1,", "n=2,");
    assert_clean("broken", [&base, &ours, &theirs], &want);
}

/// Three versions that apply `ours` and `theirs`, lists of replacements, to
/// `base`, and the text with both.
fn edited(base: &str, ours: &[(&str, &str)], theirs: &[(&str, &str)]) -> [String; 4] {
    let apply = |text: &str, edits: &[(&str, &str)]| {
        edits.iter().fold(text.to_owned(), |text, (from, to)| {
            assert_eq!(text.matches(from).count(), 1, "{from:?} in\n{text}");
            text.replace(from, to)
        })
    };
    let ours_text = apply(base, ours);
    let both = apply(&ours_text, theirs);
    [base.to_owned(), ours_text, apply(base, theirs), both]
}

/// A base class, a class between, and a class with room to edit.
const FAMILY: &str = "\
class Root:
    r: int
    s: int
    t: int


class Mid(Root):
    m: int
    o: int
    p: int


class Leaf(Mid):
    '''Doc.'''

    a: int
    b: int
    c: int
    d: int
";

#[test]
fn a_field_also_in_a_new_base_class_conflicts() {
    let base = "\
from typing import Literal, Mapping, TypedDict


class Blob(TypedDict):
    data: str


class Part(TypedDict, total=False):
    '''One part.'''

    inline_data: Blob
    file_data: Blob


def parts() -> list[Part]:
    return []
";
    let ours = "media_resolution: Literal[\"low\", \"high\"]";
    let theirs = "media_resolution: Mapping[str, str]";
    let class = format!(
        "class Meta(TypedDict, total=False):\n    {theirs}\n\n\nclass Part(Meta, total=False):"
    );
    let [b, o, t, _] = edited(
        base,
        &[(
            "    file_data: Blob\n",
            &format!("    file_data: Blob\n    {ours}\n"),
        )],
        &[
            ("class Part(TypedDict, total=False):", &class),
            (
                "    inline_data: Blob\n",
                "    video_metadata: Blob\n    inline_data: Blob\n",
            ),
        ],
    );
    assert_conflict("new base", [&b, &o, &t], &[ours, theirs]);
}

#[test]
fn a_field_also_in_an_existing_ancestor_conflicts() {
    let leaf = ("    d: int\n", "    d: int\n    n: str\n");
    for (name, ours, theirs) in [
        (
            "parent",
            vec![leaf],
            vec![("    m: int\n", "    n: bytes\n    m: int\n")],
        ),
        (
            "grandparent",
            vec![leaf],
            vec![("    r: int\n", "    n: bytes\n    r: int\n")],
        ),
        (
            "renamed by the side that adds to it",
            vec![leaf, ("class Leaf(", "class Tip(")],
            vec![("    r: int\n", "    n: bytes\n    r: int\n")],
        ),
        (
            "renamed by the other side",
            vec![leaf],
            vec![
                ("    r: int\n", "    n: bytes\n    r: int\n"),
                ("class Leaf(", "class Tip("),
            ],
        ),
    ] {
        let [b, o, t, _] = edited(FAMILY, &ours, &theirs);
        assert_conflict(name, [&b, &o, &t], &["n: str", "n: bytes"]);
    }
}

#[test]
fn a_field_that_agrees_with_the_ancestors_merges_clean() {
    for (name, leaf, root) in [
        ("same type", "n: dict[str, int]", "n: dict[str, int]"),
        ("spaced differently", "n: dict[str, int]", "n: dict[str,int]"),
        ("no annotations", "n = 1", "n = 2"),
        ("one annotation", "n = 1", "n: int = 2"),
        ("other names", "n: str", "k: bytes"),
    ] {
        let leaf = format!("    d: int\n    {leaf}\n");
        let root = format!("    {root}\n    r: int\n");
        let [b, o, t, both] = edited(
            FAMILY,
            &[("    d: int\n", &leaf)],
            &[("    r: int\n", &root)],
        );
        assert_clean(name, [&b, &o, &t], &both);
    }
    // Two classes that have nothing to do with each other.
    let apart = FAMILY.replace("(Mid)", "").replace("(Root)", "");
    let [b, o, t, both] = edited(
        &apart,
        &[("    d: int\n", "    d: int\n    n: str\n")],
        &[("    r: int\n", "    n: bytes\n    r: int\n")],
    );
    assert_clean("unrelated", [&b, &o, &t], &both);
}

#[test]
fn an_override_an_input_has_adds_no_conflict() {
    // In base: each side changes something else.
    let base = FAMILY
        .replace("    s: int\n", "    s: int\n    n: bytes\n")
        .replace("    c: int\n", "    c: int\n    n: str\n");
    let [b, o, t, both] = edited(
        &base,
        &[("    a: int\n", "    a: bool\n")],
        &[("    r: int\n", "    r: bool\n")],
    );
    assert_clean("in base", [&b, &o, &t], &both);
    // One side adds both.
    let [b, o, t, both] = edited(
        FAMILY,
        &[
            ("    d: int\n", "    d: int\n    n: str\n"),
            ("    r: int\n", "    n: bytes\n    r: int\n"),
        ],
        &[("    o: int\n", "    o: bool\n")],
    );
    assert_clean("in one side", [&b, &o, &t], &both);
}
