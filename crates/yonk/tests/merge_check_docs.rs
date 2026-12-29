//! The merge check hooks `yonk setup` and `yonk init` install (bead
//! yonk-slg.16) are documented (bead yonk-dd65): `README.md` and
//! `docs/ARCHITECTURE.md` name each hook and the `--no-merge-check` opt-out,
//! and `docs/ARCHITECTURE.md` names the hook exit code the scripts test.
//! The rival-test rule and its cross-file check (bead yonk-rs7l) are
//! documented there too, with the fixture they come from.

#[path = "../src/test_support.rs"]
mod test_support;

fn read(rel: &str) -> String {
    let p = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
}

#[test]
fn merge_check_hooks_are_documented() {
    for doc in ["README.md", "docs/ARCHITECTURE.md"] {
        let text = read(doc);
        for needle in [
            "`pre-merge-commit`",
            "`pre-commit`",
            "`post-merge`",
            "`post-rewrite`",
            "`post-commit`",
            "--no-merge-check",
            "yonk init --undo",
            "--uninstall",
            ".pre-yonk",
        ] {
            assert!(text.contains(needle), "{doc} does not mention {needle}");
        }
    }
    let arch = read("docs/ARCHITECTURE.md");
    for needle in [
        "yonk check --hook",
        "exits 3",
        "fail open",
        "core.hooksPath",
    ] {
        assert!(
            arch.contains(needle),
            "docs/ARCHITECTURE.md does not mention {needle}"
        );
    }
}

#[test]
fn hook_commands_in_setup_match_the_documented_exit_code() {
    // The doc says only exit 3 stops a commit; the hook commands test it.
    let setup = read("crates/yonk/src/setup.rs");
    assert!(setup.contains("HOOK_EXIT_BREAK: u8 = 3;"));
    assert!(setup.contains("yonk check --hook pre-merge-commit || test $? -ne 3 || exit 1"));
    // post-rewrite can only report: it never fails the rebase.
    assert!(setup.contains("yonk check --hook post-rewrite <\\\"$yonk_rw\\\" || :"));
    // post-commit (cherry-pick) can only report too.
    assert!(setup.contains("yonk check --hook post-commit || :"));
}

#[test]
fn rival_test_rule_is_documented() {
    let arch = read("docs/ARCHITECTURE.md");
    let (_, rest) = arch
        .split_once("\n### Rival tests")
        .expect("docs/ARCHITECTURE.md has a `### Rival tests` section");
    let (section, _) = rest
        .split_once("\n### ")
        .expect("a section follows `### Rival tests`");
    for needle in [
        "`rival_adds`",
        "`RunLog::rival_tests`",
        "js_describe_rival_case_adds_conflict",
        // Drop this line, here and in the doc, once a command reports pairs.
        "No command calls it yet",
    ] {
        assert!(
            section.contains(needle),
            "the rival tests section does not mention {needle}"
        );
    }
    let fixture = test_support::manifest_dir()
        .join("../../tests/fixtures/js_describe_rival_case_adds_conflict");
    assert!(fixture.is_dir(), "{} is missing", fixture.display());
}
