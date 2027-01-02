//! The README documents `yonk stats --badge` and `yonk stats --card` (bead
//! yonk-6q6). Every `yonk stats` line in its "Show what Yonk saved" section
//! must run as written, so the docs can't drift from the CLI.
//!
//! The README leads with the benchmark's wins. The wrong merges and their
//! status are in `docs/BENCHMARK.md`, which it must link and not contradict.

#[path = "support/open_merges.rs"]
mod open_merges;
#[path = "../src/test_support.rs"]
mod test_support;

use open_merges::{bold_lead, open_in_benchmark, BENCHMARK};

use std::path::PathBuf;
use std::process::Command;

fn repo_file(path: &str) -> String {
    let root = test_support::manifest_dir().join("../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn readme() -> String {
    repo_file("README.md")
}

/// The README section about stats, up to the next heading.
fn stats_section(readme: &str) -> &str {
    let start = readme
        .find("### Show what Yonk saved")
        .expect("README has a \"Show what Yonk saved\" section");
    let rest = &readme[start + 3..];
    let end = rest.find("\n#").map_or(rest.len(), |i| i + 1);
    &rest[..end]
}

fn documented_commands(section: &str) -> Vec<&str> {
    section
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("yonk stats"))
        .collect()
}

fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-readme-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let st = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .status()
        .expect("git is installed");
    assert!(st.success(), "git init failed");
    dir
}

#[test]
fn readme_documents_the_card_next_to_the_badge() {
    let text = readme();
    let section = stats_section(&text);
    let cmds = documented_commands(section);
    assert!(cmds.contains(&"yonk stats --badge"), "{cmds:?}");
    assert!(
        cmds.iter().any(|c| c.starts_with("yonk stats --card")),
        "{cmds:?}"
    );
    assert!(section.contains("1200x630"));
    assert!(section.contains("nothing is uploaded"));
}

#[test]
fn every_documented_stats_command_runs() {
    let text = readme();
    let cmds = documented_commands(stats_section(&text));
    let repo = temp_repo("cmds");
    for cmd in cmds {
        let args: Vec<&str> = cmd.split_whitespace().skip(1).collect();
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(&args)
            .current_dir(&repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "`{cmd}` failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        if let Some(i) = args.iter().position(|a| *a == "-o") {
            let svg = std::fs::read_to_string(repo.join(args[i + 1])).unwrap();
            assert!(
                svg.trim_start().starts_with("<svg"),
                "`{cmd}` wrote {svg:.80}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// The paragraphs, list items, table rows and headings of a Markdown text,
/// each joined onto one line.
fn blocks(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for line in text.lines() {
        let trimmed = line.trim();
        let starts = ["- ", "|", "#"].iter().any(|p| trimmed.starts_with(p));
        match out.last_mut() {
            _ if trimmed.is_empty() => {}
            Some(block) if open && !starts => {
                block.push(' ');
                block.push_str(trimmed);
            }
            _ => out.push(trimmed.to_string()),
        }
        open = !trimmed.is_empty() && !trimmed.starts_with('#');
    }
    out
}

/// While `docs/BENCHMARK.md` has wrong merges open, the README links it in its
/// answer about them and never promises that there are none.
#[test]
fn readme_links_the_wrong_merges_and_promises_no_perfection() {
    let mut problems = Vec::new();
    let open = open_in_benchmark(blocks(&repo_file(BENCHMARK)), &mut problems);
    assert!(problems.is_empty(), "{}", problems.join("\n"));

    let readme = readme();
    let blocks = blocks(&readme);
    let answer = blocks
        .iter()
        .find(|b| bold_lead(b) == Some("What if a merge is wrong?"))
        .expect("the README's FAQ says what to do about a wrong merge");
    assert!(answer.contains("](docs/BENCHMARK.md)"), "{answer}");
    assert!(answer.contains("`yonk report`"), "{answer}");

    let text = blocks.join("\n").to_lowercase();
    assert!(!text.contains("honest part"));
    if !open.is_empty() {
        for claim in [
            "never wrong",
            "zero wrong merges",
            "no wrong merges",
            "no false clean merges",
        ] {
            assert!(!text.contains(claim), "the README claims {claim:?}");
        }
    }
}
