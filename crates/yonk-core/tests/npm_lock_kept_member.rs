//! A line of a `package-lock.json` that one side kept while it deleted the
//! header above, so that it is now under another key, and that the other side
//! deleted. By key both sides removed it and one added it elsewhere, so the
//! merge by key brought it back: now a conflict, as git gives.

use std::path::Path;

use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

const PATHS: [&str; 2] = ["package-lock.json", "npm-shrinkwrap.json"];

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    let report = merge_files_report(Path::new(path), base, ours, theirs, &opts);
    report.expect("merges").outcome
}

/// A conflict in both side orders.
fn assert_conflict(name: &str, base: &str, ours: &str, theirs: &str) {
    for path in PATHS {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            if let MergeOutcome::Clean(text) = merge(path, base, o, t) {
                panic!("{name}, {path}: clean\n{text}");
            }
        }
    }
}

/// Merges cleanly to JSON equal to `want`, in both side orders.
fn assert_clean(name: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    for path in PATHS {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            match merge(path, base, o, t) {
                MergeOutcome::Clean(text) => assert_eq!(json(&text), json(want), "{name}, {path}"),
                conflict => panic!("{name}, {path}: {conflict:?}"),
            }
        }
    }
}

/// `value` as npm prints it.
fn lock(value: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(value).unwrap();
    format!("{value:#}\n")
}

/// `text` without the lines from the first that holds `from` to the first
/// after it that holds `to`.
fn without(text: &str, from: &str, to: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines.iter().position(|l| l.contains(from)).unwrap();
    let last = first + lines[first..].iter().position(|l| l.contains(to)).unwrap();
    let text = [&lines[..first], &lines[last + 1..], &[""]].concat();
    let text = text.join("\n");
    serde_json::from_str::<serde_json::Value>(&text).expect("still JSON");
    text
}

/// The ticket's merge, in the project's own entry, in another package's, and
/// in a version 1 lockfile.
#[test]
fn a_deleted_dependency_does_not_come_back_under_another_section() {
    let sections = r#""dependencies": {"type": "1", "vary": "1"},
        "peerDependencies": {"after": "1", "connect": "1", "zed": "1"}"#;
    for (name, text) in [
        ("the project", format!(r#"{{"packages": {{"": {{{sections}}}}}}}"#)),
        (
            "a package",
            format!(r#"{{"packages": {{"": {{}}, "node_modules/a": {{"version": "1.0.0", {sections}}}}}}}"#),
        ),
        (
            "version 1",
            r#"{"dependencies": {"a": {"requires": {"type": "1", "vary": "1"}},
                "b": {"requires": {"after": "1", "connect": "1", "zed": "1"}}}}"#
                .to_owned(),
        ),
    ] {
        let base = lock(&text);
        let ours = without(&base, "vary", "connect");
        let theirs = without(&base, "type", "after");
        assert_conflict(name, &base, &ours, &theirs);
    }
}

/// The lines from one package's dependencies to the next one's.
#[test]
fn a_deleted_package_leaves_no_dependency_in_the_one_above() {
    let base = lock(
        r#"{"packages": {
            "node_modules/a": {"version": "1.0.0", "dependencies": {"ms": "1", "type": "1"}},
            "node_modules/b": {"version": "2.0.0", "dependencies": {"vary": "1", "zed": "1"}},
            "node_modules/c": {"version": "3.0.0"}
        }}"#,
    );
    let ours = without(&base, "\"type\"", "vary");
    let theirs = without(&base, "node_modules/b", "    },");
    assert!(!theirs.contains("zed"));
    assert_conflict("the next package", &base, &ours, &theirs);
}

/// What npm writes every day still merges by key.
#[test]
fn lines_that_only_look_alike_still_merge() {
    let package = |name: &str, version: &str| {
        format!(
            r#""node_modules/{name}": {{"version": "{version}", "dev": true,
                "license": "MIT", "dependencies": {{"ms": "^2.1.3"}}}}"#
        )
    };
    let packages = |list: &[String]| lock(&format!(r#"{{"packages": {{{}}}}}"#, list.join(",")));
    let (a, b, c) = (package("a", "1.0.0"), package("b", "1.0.0"), package("c", "4.0.0"));
    let z = package("z", "1.0.0");

    // Both removed `b`; ours has the new `c` in its place.
    let new_z = package("z", "1.0.1");
    let base = packages(&[a.clone(), b.clone(), z.clone()]);
    let ours = packages(&[a.clone(), c.clone(), z.clone()]);
    let theirs = packages(&[a.clone(), new_z.clone()]);
    let want = packages(&[a.clone(), c, new_z]);
    assert_clean("a new package", &base, &ours, &theirs, &want);

    // Ours hoisted the nested `b`; theirs removed it with `a`'s need for it.
    let nested = package("a/node_modules/b", "1.0.0");
    let base = packages(&[a.clone(), nested, z.clone()]);
    let ours = packages(&[a.clone(), b, z.clone()]);
    let theirs = packages(&[a, z]);
    assert_clean("hoisted", &base, &ours, &theirs, &ours);
}

/// Both sides removed `b`, and theirs was written by a newer npm, which adds a
/// `license` to every entry: the one of `a` is where the one of `b` was.
#[test]
fn a_license_added_to_every_package_still_merges() {
    let lock = |a: &str, b: &str, z: &str| {
        lock(&format!(
            r#"{{"packages": {{"node_modules/a": {{"version": "1.0.0"{a}}}{b},
                "node_modules/z": {{"version": "{z}"}}}}}}"#
        ))
    };
    let (mit, b) = (
        r#", "license": "MIT""#,
        r#", "node_modules/b": {"version": "2.0.0", "license": "MIT"}"#,
    );
    let base = lock("", b, "1.0.0");
    let ours = lock("", "", "1.0.1");
    let theirs = lock(mit, "", "1.0.0");
    assert_clean("license", &base, &ours, &theirs, &lock(mit, "", "1.0.1"));
}

/// A dependency that ours really moved to another section of the project's
/// entry stays there when theirs deleted it, as in `package.json`.
#[test]
fn a_dependency_moved_between_sections_stays() {
    let root = |deps: &str, dev: &str| {
        lock(&format!(
            r#"{{"packages": {{"": {{"dependencies": {{{deps}}}, "devDependencies": {{{dev}}}}}}}}}"#
        ))
    };
    let base = root(r#""a": "1", "b": "1", "c": "1""#, r#""x": "1", "y": "1""#);
    let ours = root(r#""a": "1", "c": "1""#, r#""b": "1", "x": "1", "y": "1""#);
    let theirs = root(r#""a": "1", "c": "1""#, r#""x": "1", "y": "1", "z": "1""#);
    let want = root(r#""a": "1", "c": "1""#, r#""b": "1", "x": "1", "y": "1", "z": "1""#);
    assert_clean("moved", &base, &ours, &theirs, &want);
}
