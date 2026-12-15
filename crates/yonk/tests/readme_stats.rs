//! The README documents `yonk stats --badge` and `yonk stats --card` (bead
//! yonk-6q6). Every `yonk stats` line in its "Show what Yonk saved" section
//! must run as written, so the docs can't drift from the CLI.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

fn readme() -> String {
    let root = test_support::manifest_dir().join("../..");
    std::fs::read_to_string(root.join("README.md")).expect("README.md")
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
