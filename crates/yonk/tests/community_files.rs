//! Community files (bead yonk-xpq.21): `SECURITY.md`, `CODE_OF_CONDUCT.md`
//! and `CHANGELOG.md` exist at the repo root, have the content GitHub's
//! community profile and due diligence look for, and are linked from
//! `README.md` and `CONTRIBUTING.md`. Whether each link resolves is checked
//! by `docs_links.rs`; this test checks that the links are there.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;

const FILES: &[&str] = &["SECURITY.md", "CODE_OF_CONDUCT.md", "CHANGELOG.md"];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

/// Whether `md` has a Markdown link whose target is `file` (optionally with
/// an `#anchor`), e.g. `[x](SECURITY.md)` or `[x](SECURITY.md#scope)`.
fn links_to(md: &str, file: &str) -> bool {
    md.match_indices("](")
        .map(|(i, _)| &md[i + 2..])
        .any(|t| t.starts_with(file) && t[file.len()..].starts_with([')', '#']))
}

#[test]
fn community_files_exist_and_are_linked() {
    let readme = read("README.md");
    let contributing = read("CONTRIBUTING.md");
    for file in FILES {
        assert!(repo_root().join(file).is_file(), "{file} is missing");
        assert!(links_to(&readme, file), "README.md does not link {file}");
        assert!(
            links_to(&contributing, file),
            "CONTRIBUTING.md does not link {file}"
        );
    }
}

#[test]
fn security_policy_uses_private_reporting() {
    let text = read("SECURITY.md");
    for needle in [
        "## Supported versions",
        "## Reporting a vulnerability",
        "https://github.com/kaiserarg/yonk/security/advisories/new",
        "Acknowledgement",
    ] {
        assert!(text.contains(needle), "SECURITY.md lacks {needle:?}");
    }
    // No invented contact address and no unfilled placeholder.
    for bad in ["mailto:", "@example", "TODO", "TBD", "<email"] {
        assert!(!text.contains(bad), "SECURITY.md contains {bad:?}");
    }
}

#[test]
fn code_of_conduct_is_contributor_covenant_2_1() {
    let text = read("CODE_OF_CONDUCT.md");
    for needle in [
        "# Contributor Covenant Code of Conduct",
        "version 2.1",
        "## Enforcement Guidelines",
        "Report content",
    ] {
        assert!(text.contains(needle), "CODE_OF_CONDUCT.md lacks {needle:?}");
    }
    // The upstream template's contact placeholder must be filled in.
    assert!(
        !text.contains("[INSERT CONTACT METHOD]"),
        "CODE_OF_CONDUCT.md still has the template placeholder"
    );
}

#[test]
fn changelog_follows_keep_a_changelog() {
    let text = read("CHANGELOG.md");
    assert!(text.starts_with("# Changelog\n"), "CHANGELOG.md title");
    assert!(text.contains("https://keepachangelog.com/en/1.1.0/"));
    let unreleased = text
        .find("## [Unreleased]")
        .expect("CHANGELOG.md has an Unreleased section");
    // The first version section is Unreleased.
    assert_eq!(text.find("\n## "), Some(unreleased - 1));
    for area in [
        "#### Merge engine",
        "#### Structured drivers",
        "#### CLI",
        "#### Integrations",
    ] {
        assert!(text.contains(area), "CHANGELOG.md has no {area:?} area");
    }
    assert!(
        text.contains("[Unreleased]: https://"),
        "CHANGELOG.md defines the [Unreleased] link"
    );
}

#[test]
fn links_to_cases() {
    let cases: &[(&str, &str, bool)] = &[
        ("see [s](SECURITY.md)", "SECURITY.md", true),
        ("see [s](SECURITY.md#scope)", "SECURITY.md", true),
        ("see SECURITY.md", "SECURITY.md", false),
        ("[s](SECURITY.md.bak)", "SECURITY.md", false),
        ("[s](docs/SECURITY.md)", "SECURITY.md", false),
    ];
    for (md, file, want) in cases {
        assert_eq!(links_to(md, file), *want, "{md}");
    }
}
