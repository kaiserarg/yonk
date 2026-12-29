//! Bead yonk-cw5k9.72: a JSON list whose items `metadata.name` tells apart, as
//! Kubernetes writes them. Git's lines conflict where both sides add an item at
//! one place; Yonk keeps both, also when one side edits or removes another
//! item, and keeps a sorted list sorted. Anything unsure stays a conflict.

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

fn yonk(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merges")
    .outcome
}

fn assert_git_conflicts(name: &str, base: &str, ours: &str, theirs: &str) {
    let git = merge_lines(base, ours, theirs, &Labels::default());
    assert!(!git.is_clean(), "{name}: git merges it clean");
}

/// Git conflicts, and Yonk gives `want` for ours and theirs and `swapped` with
/// the sides swapped.
fn assert_keeps_both(name: &str, path: &str, [b, o, t]: [&str; 3], want: &str, swapped: &str) {
    for (o, t, want) in [(o, t, want), (t, o, swapped)] {
        assert_git_conflicts(name, b, o, t);
        assert_eq!(
            yonk(path, b, o, t),
            MergeOutcome::Clean(want.to_owned()),
            "{name}"
        );
    }
}

/// Git conflicts, and so does Yonk, in both side orders.
fn assert_conflict(name: &str, path: &str, [b, o, t]: [&str; 3]) {
    for (o, t) in [(o, t), (t, o)] {
        assert_git_conflicts(name, b, o, t);
        let r = yonk(path, b, o, t);
        assert!(r.conflicts() > 0, "{name}: {}", r.text());
    }
}

const PATH: &str = "flags.json";

/// An item: its name, its version and its `spec.stage`.
fn item(name: &str, version: &str, stage: &str) -> String {
    raw(&format!(r#""name": "{name}""#), version, stage, "")
}

/// An item from the text of its name member, with `more` members before
/// `metadata`. Enough lines differ for git to see a removed item as one.
fn raw(name: &str, version: &str, stage: &str, more: &str) -> String {
    format!(
        r#"{{{more}"metadata": {{{name}, "resourceVersion": "{version}"}}, "spec": {{"about": "Flag {version}", "stage": "{stage}", "docs": "/docs/{version}"}}}}"#
    )
}

/// `text` printed as `JSON.stringify` does. Escapes are kept as written.
fn pretty(text: &str) -> String {
    let guarded = text.replace("\\u", "\\\\u");
    let value: serde_json::Value = serde_json::from_str(&guarded).expect("JSON");
    serde_json::to_string_pretty(&value)
        .expect("prints")
        .replace("\\\\u", "\\u")
        + "\n"
}

fn list(items: &[&String]) -> String {
    counted("", items)
}

/// A list with `more` members before its items.
fn counted(more: &str, items: &[&String]) -> String {
    let items: Vec<&str> = items.iter().map(|s| s.as_str()).collect();
    pretty(&format!(
        r#"{{"kind": "List", {more}"items": [{}]}}"#,
        items.join(", ")
    ))
}

/// Old items `a`, `c`, `m` and `x`, with an unlike version each.
fn old() -> [String; 4] {
    ["a", "c", "m", "x"].map(|n| item(n, &format!("10{n}"), "beta"))
}

fn check_clean(name: &str, [b, o, t]: [&[&String]; 3], want: &[&String], swapped: &[&String]) {
    assert_keeps_both(
        name,
        PATH,
        [&list(b), &list(o), &list(t)],
        &list(want),
        &list(swapped),
    );
}

fn check_conflict(name: &str, [b, o, t]: [&[&String]; 3]) {
    assert_conflict(name, PATH, [&list(b), &list(o), &list(t)]);
}

#[test]
fn a_sorted_list_with_an_edit_or_a_removal_elsewhere() {
    let [a, c, m, x] = &old();
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let a2 = &item("a", "203", "stable");
    let c2 = &item("c", "204", "stable");
    let base: &[&String] = &[a, c, m, x];
    // Both side orders give the same bytes: the names decide the order.
    for (name, ours, theirs, want) in [
        (
            "only additions",
            &[a, c, m, p, x][..],
            &[a, c, m, n, x][..],
            &[a, c, m, n, p, x][..],
        ),
        (
            "an edit",
            &[a2, c, m, p, x],
            &[a, c, m, n, x],
            &[a2, c, m, n, p, x],
        ),
        (
            "a removal",
            &[c, m, p, x],
            &[a, c, m, n, x],
            &[c, m, n, p, x],
        ),
        (
            "an edit on each side",
            &[a2, c, m, p, x],
            &[a, c2, m, n, x],
            &[a2, c2, m, n, p, x],
        ),
        (
            "a removal beside the new items",
            &[a, c, m, p],
            &[a, c, m, n, x],
            &[a, c, m, n, p],
        ),
    ] {
        check_clean(name, [base, ours, theirs], want, want);
    }
}

#[test]
fn an_unsorted_list_keeps_its_order_with_ours_first() {
    let [a, c, m, x] = &old();
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let x2 = &item("x", "203", "stable");
    check_clean(
        "unsorted",
        [&[x, a, m, c], &[x2, a, m, p, c], &[x, a, m, n, c]],
        &[x2, a, m, p, n, c],
        &[x2, a, m, n, p, c],
    );
    // One version out of order is enough.
    let b = &item("b", "204", "beta");
    check_clean(
        "theirs not sorted",
        [&[a, c, m, x], &[a, c, m, n, x], &[a, c, m, b, x]],
        &[a, c, m, n, b, x],
        &[a, c, m, b, n, x],
    );
}

#[test]
fn one_name_added_by_both_conflicts() {
    let [a, c, m, x] = &old();
    let base: &[&String] = &[a, c, m, x];
    let n = &item("n", "201", "beta");
    let p = &item("p", "202", "beta");
    let later = &item("n", "203", "beta");
    let escaped = &raw(r#""name": "\u006e""#, "204", "beta", "");
    let kind = |k: &str, v: &str| raw(r#""name": "n""#, v, "beta", &format!(r#""kind": "{k}", "#));
    let space = |s: &str, v: &str| {
        let name = format!(r#""name": "n", "namespace": "{s}""#);
        raw(&name, v, "beta", "")
    };
    for (name, ours, theirs) in [
        ("other version", n, later),
        ("escaped", n, escaped),
        ("other kind", &kind("Role", "205"), &kind("User", "206")),
        ("other namespace", &space("s1", "207"), &space("s2", "208")),
    ] {
        check_conflict(name, [base, &[a, c, m, ours, x], &[a, c, m, theirs, x]]);
        check_conflict(
            &format!("{name}, and one more item"),
            [base, &[a, c, m, ours, p, x], &[a, c, m, theirs, x]],
        );
    }
}

#[test]
fn one_old_item_touched_by_both_conflicts() {
    let [a, c, m, x] = &old();
    let base: &[&String] = &[a, c, m, x];
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let (a2, a3) = (&item("a", "203", "stable"), &item("a", "204", "gone"));
    check_conflict("edited", [base, &[a2, c, m, n, x], &[a3, c, m, p, x]]);
    check_conflict("edited alike", [base, &[a2, c, m, n, x], &[a2, c, m, p, x]]);
    check_conflict("edited, removed", [base, &[a2, c, m, n, x], &[c, m, p, x]]);
    check_conflict("removed", [base, &[c, m, n, x], &[c, m, p, x]]);
}

/// The other side only adds an item of its own.
#[test]
fn a_change_that_may_be_another_object_conflicts() {
    let [a, c, m, x] = &old();
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let plain: &[&String] = &[a, c, m, x];
    let a_kind = |k: &str| {
        raw(
            r#""name": "a""#,
            "203",
            "beta",
            &format!(r#""{k}": "Role", "#),
        )
    };
    let a_space = &raw(r#""name": "a", "namespace": "s""#, "204", "beta", "");
    let a_space_2 = &raw(r#""name": "a", "namespace": "s2""#, "204", "beta", "");
    let (kind, version) = (&a_kind("kind"), &a_kind("apiVersion"));
    let user = &raw(r#""name": "a""#, "203", "beta", r#""kind": "User", "#);
    for (name, was, now) in [
        ("a new kind", a, kind),
        ("another kind", kind, user),
        ("no kind", kind, a),
        ("a new apiVersion", a, version),
        ("a new namespace", a, a_space),
        ("another namespace", a_space, a_space_2),
    ] {
        check_conflict(
            name,
            [&[was, c, m, x], &[now, c, m, n, x], &[was, c, m, p, x]],
        );
    }
    check_conflict(
        "a name of base with another kind",
        [plain, &[a, c, m, n, user, x], &[a, c, m, p, x]],
    );
    check_conflict("moved", [plain, &[c, a, m, n, x], &[a, c, m, p, x]]);
}

#[test]
fn an_item_without_a_usable_name_conflicts() {
    let [a, c, m, x] = &old();
    let p = &item("p", "202", "beta");
    for (name, member) in [
        ("missing", r#""title": "n""#),
        ("empty", r#""name": """#),
        ("a number", r#""name": 5"#),
        ("null", r#""name": null"#),
        ("undecodable", r#""name": "\ud800""#),
    ] {
        let bad = &raw(member, "201", "beta", "");
        check_conflict(name, [&[a, c, m, x], &[a, c, m, bad, x], &[a, c, m, p, x]]);
        check_conflict(
            &format!("{name}, in base"),
            [&[a, bad, x], &[a, bad, m, x], &[a, bad, p, x]],
        );
    }
}

#[test]
fn a_shared_new_value_conflicts() {
    let port = |name: &str, version: &str, port: u32| {
        let name = format!(r#""name": "{name}""#);
        raw(&name, version, "beta", &format!(r#""port": {port}, "#))
    };
    let (a, c, x) = (&port("a", "1a", 1), &port("c", "1c", 2), &port("x", "1x", 3));
    let (n, p) = (&port("n", "201", 7), &port("p", "202", 7));
    let p8 = &port("p", "202", 8);
    let a7 = &port("a", "203", 7);
    let base: &[&String] = &[a, c, x];
    check_conflict("two new items", [base, &[a, c, n, x], &[a, c, p, x]]);
    check_conflict("an edited one", [base, &[a7, c, p8, x], &[a, c, n, x]]);
    let want: &[&String] = &[a, c, n, p8, x];
    check_clean(
        "other ports",
        [base, &[a, c, n, x], &[a, c, p8, x]],
        want,
        want,
    );
}

#[test]
fn a_mention_of_a_removed_item_conflicts() {
    let [a, c, m, x] = &old();
    let n = &item("n", "201", "beta");
    let base: &[&String] = &[a, c, m, x];
    let needs = |name: &str, needed: &str| {
        let name = format!(r#""name": "{name}", "needs": [{{"flag": "{needed}"}}]"#);
        raw(&name, "202", "beta", "")
    };
    for (name, needed) in [("plain", "a"), ("escaped", "\\u0061")] {
        let p = &needs("p", needed);
        check_conflict(name, [base, &[c, m, n, x], &[a, c, m, p, x]]);
    }
    let (p, c2) = (&item("p", "203", "beta"), &needs("c", "a"));
    check_conflict("in an edit", [base, &[c, m, n, x], &[a, c2, m, p, x]]);
    let p = &needs("p", "c");
    let want: &[&String] = &[c, m, n, p, x];
    check_clean(
        "of a kept item",
        [base, &[c, m, n, x], &[a, c, m, p, x]],
        want,
        want,
    );
}

/// Both sides raised a count that would be wrong for the merged list.
#[test]
fn a_count_both_sides_raised_conflicts() {
    let [a, c, m, x] = &old();
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let a2 = &item("a", "203", "stable");
    let doc = |total: u32, items: &[&String]| {
        counted(&format!(r#""meta": {{"total": {total}}}, "#), items)
    };
    let b = doc(4, &[a, c, m, x]);
    for (name, ours) in [
        ("with an edit", &[a2, c, m, n, x][..]),
        ("additions only", &[a, c, m, n, x]),
    ] {
        let theirs = &[a, c, m, p, x];
        assert_conflict(name, PATH, [&b, &doc(5, ours), &doc(5, theirs)]);
        // The count alone decides.
        let mut want = ours.to_vec();
        want.insert(4, p);
        let want = doc(4, &want);
        let (ours, theirs) = (doc(4, ours), doc(4, theirs));
        assert_keeps_both(name, PATH, [&b, &ours, &theirs], &want, &want);
    }
}

/// The count sits in an item of another list, which both sides also edited.
#[test]
fn a_count_in_another_named_list_conflicts() {
    let [a, c, m, x] = &old();
    let (n, p) = (&item("n", "201", "beta"), &item("p", "202", "beta"));
    let doc = |total: &str, other: &str, items: &[&String]| {
        let more = format!(
            r#""counts": [{{"metadata": {{"name": "flags"}}, "total": {total}}}, {{"metadata": {{"name": "k1"}}, "v": "one"}}, {{"metadata": {{"name": "k2"}}, "v": "two"}}, {{"metadata": {{"name": "k3"}}, "v": "{other}"}}], "#
        );
        counted(&more, items)
    };
    let b = doc("4", "old", &[a, c, m, x]);
    let ours = doc("5", "old", &[a, c, m, n, x]);
    let theirs = doc("5", "new", &[a, c, m, p, x]);
    assert_conflict("in an item", PATH, [&b, &ours, &theirs]);
}
