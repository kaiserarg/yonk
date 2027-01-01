//! A JSON member that one side moved into another object while the other side
//! deleted it where it was. By key both sides removed it, so a merge by key
//! would keep the moved copy and lose the deletion: git's line merge decides
//! (clean without the member, or a conflict).

use std::path::Path;

use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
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

/// Git's text or a conflict, in both side orders.
fn assert_git_or_conflict(name: &str, path: &str, base: &str, ours: &str, theirs: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        if let MergeOutcome::Clean(text) = merge(path, base, o, t) {
            let git = merge_lines(base, o, t, &Labels::default());
            assert!(git.is_clean(), "{name}, {path}: git conflicts\n{text}");
            assert_eq!(text, git.text, "{name}, {path}");
        }
    }
}

/// Merges cleanly to JSON equal to `want`, in both side orders.
fn assert_clean(name: &str, path: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        match merge(path, base, o, t) {
            MergeOutcome::Clean(text) => assert_eq!(json(&text), json(want), "{name}, {path}"),
            conflict => panic!("{name}, {path}: {conflict:?}"),
        }
    }
}

/// Ours nests the old `dependencies` in a new one, by doubling its first line
/// and deleting the one of `scripts`; theirs deletes `methods`.
#[test]
fn deleted_dependency_does_not_come_back() {
    const BASE: &str = include_str!("../../../tests/fixtures/json_deleted_member_moved/base.json");
    const OURS: &str = include_str!("../../../tests/fixtures/json_deleted_member_moved/ours.json");
    const THEIRS: &str =
        include_str!("../../../tests/fixtures/json_deleted_member_moved/theirs.json");
    const GIT: &str =
        include_str!("../../../tests/fixtures/json_deleted_member_moved/expected.json");
    for path in ["package.json", "tsconfig.json", "composer.json", "x.json"] {
        for (o, t) in [(OURS, THEIRS), (THEIRS, OURS)] {
            let got = merge(path, BASE, o, t);
            assert_eq!(got, MergeOutcome::Clean(GIT.to_owned()), "{path}");
        }
    }
}

const BASE: &str = r#"{
  "name": "app",
  "deps": {
    "a": "1",
    "b": "2",
    "c": "3"
  },
  "files": [
    "lib"
  ],
  "strict": true
}
"#;

#[test]
fn a_moved_member_that_the_other_side_deleted_is_left_to_git() {
    let nested = r#"{
  "name": "app",
  "deps": {
    "deps": {
      "a": "1",
      "b": "2",
      "c": "3"
    },
    "files": [
      "lib"
    ]
  },
  "strict": true
}
"#;
    let hoisted = r#"{
  "name": "app",
  "a": "1",
  "b": "2",
  "c": "3",
  "files": [
    "lib"
  ],
  "strict": true
}
"#;
    let without_b = BASE.replace("    \"b\": \"2\",\n", "");
    let without_files = BASE.replace("  \"files\": [\n    \"lib\"\n  ],\n", "");
    let with_new = BASE.replace("    \"b\"", "    \"new\": \"9\",\n    \"b\"");
    let without_deps = BASE.replace(
        "  \"deps\": {\n    \"a\": \"1\",\n    \"b\": \"2\",\n    \"c\": \"3\"\n  },\n",
        "",
    );
    for (name, ours, theirs) in [
        ("nested, one member deleted", nested, &without_b),
        ("nested, an array deleted", nested, &without_files),
        ("nested, a member added beside", nested, &with_new),
        ("hoisted, all deleted", hoisted, &without_deps),
    ] {
        assert_ne!(theirs, BASE, "{name}");
        for path in ["package.json", "x.json"] {
            assert_git_or_conflict(name, path, BASE, ours, theirs);
        }
        // With a comment, the JSONC merge reads the file.
        let commented = |s: &str| s.replacen("{\n", "{\n  // app\n", 1);
        let [b, o, t] = [BASE, ours, theirs.as_str()].map(commented);
        assert_git_or_conflict(name, "tsconfig.json", &b, &o, &t);
    }
}

/// Moves that take nothing back still merge by key.
#[test]
fn other_moves_and_deletions_still_merge() {
    let without_b = BASE.replace("    \"b\": \"2\",\n", "");
    // Both sides moved `b` to the same place.
    let moved_b = without_b.replace("  \"strict\"", "  \"b\": \"2\",\n  \"strict\"");
    let both = moved_b.replace("\"app\"", "\"app2\"");
    assert_clean("both moved it", "x.json", BASE, &moved_b, &both, &both);
    // Ours moved `b`, theirs deleted `c` next to it.
    let without_c = BASE.replace("\"2\",\n    \"c\": \"3\"", "\"2\"");
    let want = moved_b.replace("\"1\",\n    \"c\": \"3\"", "\"1\"");
    assert_ne!(want, moved_b);
    let name = "another member deleted";
    assert_clean(name, "x.json", BASE, &moved_b, &without_c, &want);
    // Both deleted `b`; ours has an unrelated `b` elsewhere.
    let other_b = without_b.replace("  \"strict\"", "  \"b\": \"7\",\n  \"strict\"");
    let name = "same key, other value";
    assert_clean(name, "x.json", BASE, &other_b, &without_b, &other_b);
}

/// In a `package.json`, moving a dependency to another section wins over
/// deleting it, also where the sides' other edits touch.
#[test]
fn a_dependency_moved_between_sections_stays() {
    let base = r#"{
  "dependencies": {
    "a": "1.0.0",
    "b": "1.0.0"
  },
  "devDependencies": {
    "x": "1.0.0"
  }
}
"#;
    let without_b = base.replace("\"a\": \"1.0.0\",\n    \"b\": \"1.0.0\"", "\"a\": \"1.0.0\"");
    let ours = without_b.replace("    \"x\"", "    \"b\": \"1.0.0\",\n    \"x\"");
    let theirs = without_b.replace("    \"x\"", "    \"c\": \"1.0.0\",\n    \"x\"");
    let want = ours.replace("    \"x\"", "    \"c\": \"1.0.0\",\n    \"x\"");
    assert_clean("moved", "package.json", base, &ours, &theirs, &want);
}

/// One member per line, in two dependency sections.
fn two_sections(dependencies: &[&str], dev: &[&str]) -> String {
    let section = |name: &str, keys: &[&str]| {
        let lines: Vec<String> = keys
            .iter()
            .map(|k| format!("    \"{k}\": \"1.0.0\""))
            .collect();
        format!("  \"{name}\": {{\n{}\n  }}", lines.join(",\n"))
    };
    let mut sections = vec![section("dependencies", dependencies)];
    if !dev.is_empty() {
        sections.push(section("devDependencies", dev));
    }
    format!("{{\n{}\n}}\n", sections.join(",\n"))
}

/// A side that deletes or adds the lines of an object's header leaves the
/// members after it where they are, under another key. They are not moved
/// there: where the other side deleted one, it must not come back.
#[test]
fn members_under_a_changed_header_do_not_come_back() {
    let base = two_sections(
        &["type", "utils", "vary"],
        &["after", "connect", "cookie", "zed"],
    );
    let one = two_sections(&["type", "utils", "vary", "ws"], &[]);
    for (name, base, ours, theirs) in [
        (
            "both delete the header, and other lines",
            &base,
            two_sections(&["type", "utils", "zed"], &[]),
            two_sections(&["connect", "cookie", "zed"], &[]),
        ),
        (
            "ours deletes the whole section, theirs its header",
            &base,
            two_sections(&["type", "utils", "vary"], &[]),
            two_sections(
                &[
                    "type", "utils", "vary", "after", "connect", "cookie", "zed",
                ],
                &[],
            ),
        ),
        (
            "ours deletes a member, theirs adds a header above it",
            &one,
            two_sections(&["type", "utils", "ws"], &[]),
            two_sections(&["type", "utils"], &["vary", "ws"]),
        ),
    ] {
        for path in ["package.json", "composer.json", "x.json"] {
            assert_git_or_conflict(name, path, base, &ours, &theirs);
        }
    }
}

/// The last dependency of a section moved to another one, and the section
/// went with it: the move still wins over the deletion.
#[test]
fn a_dependency_moved_out_of_a_section_that_went_away_stays() {
    let base = two_sections(&["a", "c", "e"], &["b"]);
    let ours = two_sections(&["a", "b", "c", "e"], &[]);
    let theirs = two_sections(&["a", "c", "e", "f"], &[]);
    let want = two_sections(&["a", "b", "c", "e", "f"], &[]);
    assert_clean("moved", "package.json", &base, &ours, &theirs, &want);
}
