//! Docs and generated workflows use a Yonk Action only at a ref that exists:
//! `main`, or a tag of the release in docs/released-commands.json. A stable
//! release also has the moving major tag (docs/RELEASING.md).

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// The refs that exist once `version` is the newest release.
fn refs(version: &str) -> Vec<String> {
    let mut refs = vec!["main".to_string(), format!("v{version}")];
    // Pre-releases never move the major tag.
    if !version.contains('-') {
        refs.push(format!("v{}", version.split('.').next().unwrap()));
    }
    refs
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._-".contains(c)
}

/// Each ref that `line` puts on this repository or an Action in it.
fn used(line: &str) -> Vec<&str> {
    const REPO: &str = "kaiserarg/yonk";
    let mut found = Vec::new();
    for (at, _) in line.match_indices(REPO) {
        // `ghcr.io/kaiserarg/yonk@...` is an image, not an Action.
        if line[..at].ends_with('/') {
            continue;
        }
        let rest = line[at + REPO.len()..].trim_start_matches(|c| c == '/' || name_char(c));
        if let Some(rest) = rest.strip_prefix('@') {
            let end = rest.find(|c| !name_char(c)).unwrap_or(rest.len());
            found.push(rest[..end].trim_end_matches('.'));
        }
    }
    found
}

/// What people read, and the sources that write workflows.
fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            // Tests hold refs that must be refused.
            if !["target", "node_modules", "tests", ".git"].contains(&name.as_str()) {
                files(&path, found);
            }
        } else if path.extension().is_some_and(|e| {
            ["md", "yml", "yaml", "txt", "rs", "py", "sh"]
                .iter()
                .any(|x| e == *x)
        }) {
            found.push(path);
        }
    }
}

#[test]
fn actions_are_used_only_at_refs_that_exist() {
    let released =
        std::fs::read_to_string(repo_root().join("docs/released-commands.json")).unwrap();
    let released: serde_json::Value = serde_json::from_str(&released).unwrap();
    let exist = refs(released["version"].as_str().expect("a version"));
    let mut all = Vec::new();
    files(&repo_root(), &mut all);
    let mut seen = 0;
    let mut wrong = Vec::new();
    for path in all {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (i, line) in text.lines().enumerate() {
            for used in used(line) {
                seen += 1;
                if !exist.iter().any(|r| r == used) {
                    wrong.push(format!("{}:{}: @{used}", path.display(), i + 1));
                }
            }
        }
    }
    assert!(seen > 10, "the scan found only {seen} uses");
    assert!(
        wrong.is_empty(),
        "these refs don't exist; use one of {exist:?}:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn a_major_tag_exists_only_after_a_stable_release() {
    assert_eq!(refs("0.0.1-beta.1"), ["main", "v0.0.1-beta.1"]);
    assert_eq!(refs("0.1.0"), ["main", "v0.1.0", "v0"]);
}

#[test]
fn the_scan_reads_each_form_of_a_ref() {
    let cases: &[(&str, &[&str])] = &[
        ("- uses: kaiserarg/yonk/setup-action@v0", &["v0"]),
        ("uses: \"kaiserarg/yonk@v0.0.1-beta.1\"", &["v0.0.1-beta.1"]),
        ("plain(\"kaiserarg/yonk/action/queue@main\")", &["main"]),
        ("Use `kaiserarg/yonk/action@v1`.", &["v1"]),
        ("pin kaiserarg/yonk/action@main.", &["main"]),
        ("docker pull ghcr.io/kaiserarg/yonk@sha256:0", &[]),
        ("https://github.com/kaiserarg/yonk/releases", &[]),
    ];
    for (line, want) in cases {
        assert_eq!(used(line), *want, "{line}");
    }
}
