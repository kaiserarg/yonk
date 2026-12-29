//! Two Alembic revisions that both sides added on the same `down_revision`
//! (bead yonk-y5bn0). Git merges two new files clean; `alembic upgrade head`
//! then stops at two heads.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::{parse::parse_entities, Language};

/// A path and its base, ours, theirs and merged text; "" where it is absent.
type File = (String, [String; 4]);

const B2: &str = "alembic/versions/b2.py";
const C3: &str = "alembic/versions/c3.py";
const D4: &str = "alembic/versions/d4.py";
const OLD: &str = "alembic/versions/a1.py";
const BODY: &str = "\n\ndef upgrade():\n    pass\n\n\ndef downgrade():\n    pass\n";

/// A revision whose `down_revision` is this expression.
fn revision(id: &str, down: &str) -> String {
    revision_with(id, down, "")
}

/// The same with further top-level lines.
fn revision_with(id: &str, down: &str, extra: &str) -> String {
    format!("revision = \"{id}\"\ndown_revision = {down}\n{extra}{BODY}")
}

fn b2() -> String {
    revision("b2", r#""a1""#)
}

fn c3() -> String {
    revision("c3", r#""a1""#)
}

fn file(path: &str, versions: [&str; 4]) -> File {
    (path.to_string(), versions.map(str::to_string))
}

fn ours(path: &str, text: &str) -> File {
    file(path, ["", text, "", text])
}

fn theirs(path: &str, text: &str) -> File {
    file(path, ["", "", text, text])
}

/// Added by the merge itself.
fn merged_only(path: &str, text: &str) -> File {
    file(path, ["", "", "", text])
}

/// In the base, and changed by ours without touching what it assigns.
fn touched(path: &str, text: &str) -> File {
    let new = format!("# Reviewed.\n{text}");
    file(path, [text, &new, text, &new])
}

/// The bead's example: `b2` from ours, `c3` from theirs.
fn siblings() -> Vec<File> {
    vec![ours(B2, &b2()), theirs(C3, &c3())]
}

fn siblings_and(file: File) -> Vec<File> {
    let mut files = siblings();
    files.push(file);
    files
}

fn findings(files: &[File]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&versions)
}

fn swapped(files: &[File]) -> Vec<File> {
    files
        .iter()
        .cloned()
        .map(|(path, [base, ours, theirs, merged])| (path, [base, theirs, ours, merged]))
        .collect()
}

fn assert_parses(name: &str, files: &[File]) {
    for (path, versions) in files.iter().filter(|(p, _)| p.ends_with(".py")) {
        for text in versions.iter().filter(|t| !t.is_empty()) {
            assert!(
                parse_entities(Language::Python, text).is_ok(),
                "{name}: {path} does not parse:\n{text}"
            );
        }
    }
}

/// One finding, naming ours' head `a`, theirs' head `b` and the parent `a1`, in
/// both side orders.
fn reports(name: &str, files: &[File], a: &str, b: &str) {
    assert_parses(name, files);
    for (files, a, b) in [(files.to_vec(), a, b), (swapped(files), b, a)] {
        let want = Finding {
            path: Some(format!("alembic/versions/{b}.py")),
            kind: FindingKind::DuplicateDefinition,
            symbol: "a1".into(),
            side: None,
            message: format!(
                "both sides added a revision after `a1`: `{a}` (ours) and `{b}` (theirs); \
                 `alembic upgrade head` stops because there are two heads"
            ),
        };
        assert_eq!(findings(&files), [want], "{name}");
    }
}

fn silent_unparsed(name: &str, files: &[File]) {
    assert_eq!(findings(files), [], "{name}");
    assert_eq!(findings(&swapped(files)), [], "{name}, sides swapped");
}

fn silent(name: &str, files: &[File]) {
    assert_parses(name, files);
    silent_unparsed(name, files);
}

#[test]
fn two_heads() {
    let b2 = "revision = \"b2\"\ndown_revision = \"a1\"\n\n\ndef upgrade():\n    pass\n\n\n\
              def downgrade():\n    pass\n";
    let c3 = "revision = \"c3\"\ndown_revision = \"a1\"\n\n\ndef upgrade():\n    pass\n\n\n\
              def downgrade():\n    pass\n";
    reports(
        "the bead's example",
        &[ours(B2, b2), theirs(C3, c3)],
        "b2",
        "c3",
    );
}

#[test]
fn other_shapes_that_clash() {
    let template = |id: &str| {
        format!(
            "\"\"\"add a table\n\nRevision ID: {id}\nRevises: a1\n\"\"\"\n\
             from typing import Sequence, Union\n\n\
             revision: str = \"{id}\"\n\
             down_revision: Union[str, None] = \"a1\"  # the parent\n\
             branch_labels: Union[str, Sequence[str], None] = None\n\
             depends_on: Union[str, Sequence[str], None] = None\n{BODY}"
        )
    };
    reports(
        "Alembic's annotated template",
        &[ours(B2, &template("b2")), theirs(C3, &template("c3"))],
        "b2",
        "c3",
    );
    let explicit = revision_with("c3", "'a1'", "branch_labels = None\ndepends_on = ()\n");
    reports(
        "empty labels and dependencies",
        &[ours(B2, &b2()), theirs(C3, &explicit)],
        "b2",
        "c3",
    );
    reports(
        "a chain on one side",
        &siblings_and(ours(D4, &revision("d4", r#""b2""#))),
        "d4",
        "c3",
    );
    reports(
        "a tuple of one",
        &[
            ours(B2, &b2()),
            theirs(C3, &revision("c3", r#"("a1",)"#)),
        ],
        "b2",
        "c3",
    );
    reports(
        "the parent is in the merge",
        &siblings_and(touched(OLD, &revision("a1", "None"))),
        "b2",
        "c3",
    );
    reports(
        "a helper beside the revisions",
        &siblings_and(ours("alembic/versions/util.py", "X = 1\n")),
        "b2",
        "c3",
    );
}

#[test]
fn a_merge_revision_joins_them() {
    let both = revision("d4", r#"("b2", "c3")"#);
    silent("by the merge", &siblings_and(merged_only(D4, &both)));
    silent("by one side", &siblings_and(ours(D4, &both)));
    silent(
        "in another directory",
        &siblings_and(merged_only("alembic/merges/d4.py", &both)),
    );
    silent_unparsed(
        "one that does not parse",
        &siblings_and(merged_only(D4, "down_revision = (\"b2\", \"c3\"\ndef (:\n")),
    );
}

#[test]
fn branch_labels() {
    let labels = "branch_labels = (\"billing\",)\n";
    silent(
        "on a head",
        &[
            ours(B2, &b2()),
            theirs(C3, &revision_with("c3", r#""a1""#, labels)),
        ],
    );
    silent(
        "on the parent",
        &siblings_and(touched(OLD, &revision_with("a1", "None", labels))),
    );
}

#[test]
fn more_than_one_head_before_the_merge() {
    silent(
        "the parent already had a child",
        &siblings_and(touched(D4, &revision("d4", r#""a1""#))),
    );
    silent(
        "an unrelated old head",
        &siblings_and(touched(D4, &revision("d4", r#""z9""#))),
    );
    silent(
        "one side already has two heads",
        &siblings_and(ours(D4, &revision("d4", r#""a1""#))),
    );
}

#[test]
fn files_without_both_variables() {
    for (name, text) in [
        ("only revision", format!("revision = \"c3\"\n{BODY}")),
        (
            "only down_revision",
            format!("down_revision = \"a1\"\n{BODY}"),
        ),
    ] {
        silent(name, &[ours(B2, &b2()), theirs(C3, &text)]);
        let ours_too = text.replace("c3", "b2");
        silent(name, &[ours(B2, &ours_too), theirs(C3, &text)]);
    }
}

#[test]
fn one_side_only() {
    silent("one file", &[ours(B2, &b2())]);
    silent(
        "both files on one side",
        &[ours(B2, &b2()), ours(C3, &c3())],
    );
    silent(
        "the same file on both sides",
        &[file(B2, ["", &b2(), &b2(), &b2()])],
    );
    silent(
        "both files on both sides",
        &[
            file(B2, ["", &b2(), &b2(), &b2()]),
            file(C3, ["", &c3(), &c3(), &c3()]),
        ],
    );
    silent(
        "both files before the merge",
        &[touched(B2, &b2()), touched(C3, &c3())],
    );
}

#[test]
fn revisions_that_cannot_be_read() {
    let texts = [
        ("an f-string", revision("c3", r#"f"a1""#)),
        ("a name", revision("c3", "PARENT")),
        ("joined strings", revision("c3", r#""a" "1""#)),
        ("a sum", revision("c3", r#""a" + "1""#)),
        ("an escape", revision("c3", r#""\x611""#)),
        ("bytes", revision("c3", r#"b"a1""#)),
        ("a call", revision("c3", r#"str("a1")"#)),
        ("a splat", revision("c3", r#"("a1", *MORE)"#)),
        ("an empty string", revision("c3", r#""""#)),
        (
            "added to",
            revision_with("c3", r#""a1""#, "down_revision += \"0\"\n"),
        ),
        (
            "assigned again",
            revision_with("c3", r#""a1""#, "down_revision = \"b2\"\n"),
        ),
        (
            "assigned under an if",
            format!("revision = \"c3\"\nif NEW:\n    down_revision = \"a1\"\n{BODY}"),
        ),
        (
            "an id that is a name",
            format!("revision = ID\ndown_revision = \"a1\"\n{BODY}"),
        ),
        (
            "depends_on",
            revision_with("c3", r#""a1""#, "depends_on = \"b2\"\n"),
        ),
        (
            "unknown branch_labels",
            revision_with("c3", r#""a1""#, "branch_labels = LABELS\n"),
        ),
    ];
    for (name, text) in &texts {
        silent(name, &[ours(B2, &b2()), theirs(C3, text)]);
    }
}

#[test]
fn revisions_that_are_not_siblings() {
    silent(
        "different parents",
        &[ours(B2, &b2()), theirs(C3, &revision("c3", r#""a0""#))],
    );
    silent(
        "two roots",
        &[
            ours(B2, &revision("b2", "None")),
            theirs(C3, &revision("c3", "None")),
        ],
    );
    silent(
        "a root beside a child on one side",
        &siblings_and(ours(D4, &revision("d4", "None"))),
    );
    silent(
        "the same id twice",
        &[ours(B2, &b2()), theirs(C3, &b2())],
    );
    silent(
        "different directories",
        &[ours(B2, &b2()), theirs("billing/versions/c3.py", &c3())],
    );
    silent(
        "a package file",
        &[
            ours(B2, &b2()),
            theirs("alembic/versions/__init__.py", &c3()),
        ],
    );
}

#[test]
fn settled_or_changed_by_the_merge() {
    let first = revision("a1", "None");
    silent(
        "the parent is gone",
        &siblings_and(file(OLD, [&first, "", &first, ""])),
    );
    silent(
        "the merge put one after the other",
        &[
            ours(B2, &b2()),
            file(C3, ["", "", &c3(), &revision("c3", r#""b2""#)]),
        ],
    );
    silent(
        "a file in another language names one of them",
        &siblings_and(merged_only("tools/graph.lua", "join(\"b2\")\n")),
    );
}
