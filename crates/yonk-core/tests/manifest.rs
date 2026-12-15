//! The crate's crates.io page needs a README and keywords (bead yonk-zuh).

#[path = "../src/test_support.rs"]
mod test_support;

const MANIFEST: &str = include_str!("../Cargo.toml");

fn field(name: &str) -> Option<&'static str> {
    MANIFEST
        .lines()
        .take_while(|l| !l.starts_with("[dependencies]"))
        .find_map(|l| l.strip_prefix(name)?.trim_start().strip_prefix('='))
        .map(str::trim)
}

#[test]
fn manifest_points_at_an_existing_readme() {
    let readme = field("readme").expect("readme in [package]");
    let readme = readme.trim_matches('"');
    let path = test_support::manifest_dir().join(readme);
    let text = std::fs::read_to_string(&path).expect("readme file exists");
    assert!(text.contains("yonk-core"));
}

#[test]
fn manifest_has_valid_crates_io_keywords() {
    let list = field("keywords").expect("keywords in [package]");
    let inner = list.trim_start_matches('[').trim_end_matches(']');
    let keywords: Vec<&str> = inner
        .split(',')
        .map(|k| k.trim().trim_matches('"'))
        .collect();
    // crates.io: at most 5 keywords, each ASCII, <= 20 chars, starts with a letter.
    assert!(!keywords.is_empty() && keywords.len() <= 5, "{keywords:?}");
    for k in &keywords {
        assert!(k.len() <= 20, "{k}");
        assert!(k.starts_with(|c: char| c.is_ascii_alphabetic()), "{k}");
        assert!(
            k.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{k}"
        );
    }
    assert!(keywords.contains(&"merge"));
}

#[test]
fn readme_example_merges_cleanly() {
    // Mirrors the example in README.md, so it stays true.
    use yonk_core::{merge_files, MergeOptions, MergeOutcome};
    let base = "def a():\n    return 1\n";
    let ours = "def a():\n    return 1\n\ndef b():\n    return 2\n";
    let theirs = "def z():\n    return 0\n\ndef a():\n    return 1\n";
    let out = merge_files(
        std::path::Path::new("app.py"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge");
    let MergeOutcome::Clean(merged) = out else {
        panic!("expected a clean merge, got {out:?}");
    };
    assert!(merged.contains("def z()") && merged.contains("def b()"));
}
