//! CHANGELOG.md has a section for the newest published version, the one that
//! docs/released-commands.json names, so its users can tell what came later.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Whether `changelog` has the heading `## [version] - date` with entries
/// under it.
fn has_section(changelog: &str, version: &str) -> bool {
    let heading = format!("## [{version}] - ");
    let mut lines = changelog.lines();
    lines.any(|l| l.starts_with(&heading))
        && lines
            .take_while(|l| !l.starts_with("## "))
            .any(|l| l.starts_with("- "))
}

#[test]
fn the_published_version_has_its_own_section() {
    let released: serde_json::Value =
        serde_json::from_str(&read("docs/released-commands.json")).expect("released-commands.json");
    let version = released["version"].as_str().expect("a version");
    assert!(
        has_section(&read("CHANGELOG.md"), version),
        "CHANGELOG.md needs a section `## [{version}] - <date>` with what that version has"
    );
}

#[test]
fn a_section_needs_its_own_heading_and_entries() {
    let cases = [
        ("## [1.0.0] - 2027-01-01\n- a\n", true),
        ("## [Unreleased]\n- a\n\n## [1.0.0] - 2027-01-01\n\n### Added\n\n- b\n", true),
        ("## [Unreleased]\n- 1.0.0\n", false),
        ("## [1.0.0-beta.1] - 2027-01-01\n- a\n", false),
        ("## [1.0.0] - 2027-01-01\n\n## [0.9.0] - 2026-01-01\n- a\n", false),
        ("[1.0.0]: https://example.com\n- a\n", false),
    ];
    for (changelog, want) in cases {
        assert_eq!(has_section(changelog, "1.0.0"), want, "{changelog}");
    }
}
