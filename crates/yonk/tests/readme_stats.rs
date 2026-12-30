//! The README documents `yonk stats --badge` and `yonk stats --card` (bead
//! yonk-6q6). Every `yonk stats` line in its "Show what Yonk saved" section
//! must run as written, so the docs can't drift from the CLI.
//!
//! The README also says twice how many false clean merges are open, and which.
//! Both places must agree with `docs/BENCHMARK.md` (bead yonk-ufj38).

#[path = "support/open_merges.rs"]
mod open_merges;
#[path = "../src/test_support.rs"]
mod test_support;

use open_merges::{bold_lead, open_in_benchmark, stated_open, BENCHMARK};

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

fn repo_file(path: &str) -> String {
    let root = test_support::manifest_dir().join("../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn readme() -> String {
    repo_file("README.md")
}

const README_LIST: &str = "README.md, \"known false clean merges are open\" bullet";
const README_FAQ: &str = "README.md, \"Does it get anything wrong?\" answer";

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

/// Every way the two README statements and `docs/BENCHMARK.md` disagree about
/// the open false clean merges.
fn open_false_clean_problems(readme: &str, benchmark: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let readme_blocks = blocks(readme);
    let list = readme_blocks.iter().find_map(|b| {
        let lead = bold_lead(b)?;
        (lead.contains("known false clean merge") && lead.contains("open"))
            .then_some((lead, b.as_str()))
    });
    // The answer holds the count and the ids in brackets: "(two are open: ...)".
    let faq = readme_blocks
        .iter()
        .find(|b| bold_lead(b) == Some("Does it get anything wrong?"))
        .and_then(|b| {
            b.split('(')
                .skip(1)
                .filter_map(|s| s.split_once(')'))
                .map(|(inside, _)| inside)
                .find(|s| s.contains(" open"))
        })
        .map(|s| (s, s));
    let list = stated_open(README_LIST, list, &mut problems);
    let faq = stated_open(README_FAQ, faq, &mut problems);
    let bench = open_in_benchmark(blocks(benchmark), &mut problems);

    let places = [
        (README_LIST, &list),
        (README_FAQ, &faq),
        (BENCHMARK, &bench),
    ];
    let all: BTreeSet<&String> = places.iter().flat_map(|(_, ids)| *ids).collect();
    for id in all {
        let (has, lacks): (Vec<_>, Vec<_>) = places.iter().partition(|(_, ids)| ids.contains(id));
        if !lacks.is_empty() {
            let names = |p: Vec<&(&str, _)>| p.iter().map(|p| p.0).collect::<Vec<_>>().join("; ");
            problems.push(format!(
                "false clean merge `{id}` is open in [{}] but not in [{}]",
                names(has),
                names(lacks)
            ));
        }
    }
    problems
}

#[test]
fn open_false_clean_merges_agree() {
    let problems = open_false_clean_problems(&readme(), &repo_file(BENCHMARK));
    assert!(
        problems.is_empty(),
        "the open false clean merges disagree (see `open_in_benchmark` for how \
         {BENCHMARK} opens and closes one):\n{}",
        problems.join("\n")
    );
}

const SAMPLE_README: &str = "\
- **Two known false clean merges are open.** In this replay, flask
  `aaaaaaaaaaa1` is wrong. On agent PRs, vscode `bbbbbbbbbbb2`
  does not compile.
- **Slower than git.** `ccccccccccc3` is not counted.

**Does it get anything wrong?**
Yes. See [`docs/BENCHMARK.md`](docs/BENCHMARK.md) with its fix status (two are
open: flask `aaaaaaaaaaa1` and vscode `bbbbbbbbbbb2`), and the rest are fixed.
";

const SAMPLE_BENCHMARK: &str = "\
# Benchmark results

## Agent PRs

| Yonk | false clean | microsoft/vscode `bbbbbbbbbbb2` | `a.ts` | why |
| Mergiraf 0.20.0 | false clean | microsoft/vscode `ddddddddddd4` | `b.ts` | why |

## All repos

- **False clean merges: one open.** On build `c0f86749`, flask
  `aaaaaaaaaaa1` is real.

## Cross-file links, no open false clean merge

- **False clean merges: one open.** Old: `eeeeeeeeeee5`.
";

#[test]
fn matching_open_false_clean_merges_pass() {
    let one_open = SAMPLE_README
        .replace(
            "Two known false clean merges are",
            "One known false clean merge is",
        )
        .replace("On agent PRs, vscode `bbbbbbbbbbb2`", "It")
        .replace("two are\nopen", "1 is\nopen")
        .replace(" and vscode `bbbbbbbbbbb2`", "");
    let closed = SAMPLE_BENCHMARK.replace(
        "## Agent PRs",
        "## Fix\n\n- **The vscode false clean merge is closed.** `bbbbbbbbbbb2`\n  \
         conflicts now.\n\n## Agent PRs",
    );
    let none_open = "- **No known false clean merge is open.** Good.\n\n\
                     **Does it get anything wrong?**\nYes (none are open), and we say so.\n";
    let all_closed = format!("## Rerun, no open false clean merge\n\n{SAMPLE_BENCHMARK}");
    for (name, readme, benchmark) in [
        ("two open", SAMPLE_README, SAMPLE_BENCHMARK),
        ("one closed by a newer section", &one_open, &closed),
        ("all closed by a newer heading", none_open, &all_closed),
    ] {
        let problems = open_false_clean_problems(readme, benchmark);
        assert!(problems.is_empty(), "{name}: {problems:?}");
    }
}

#[test]
fn differing_open_false_clean_merges_are_reported() {
    // (name, text to replace in the README, in the benchmark, message parts)
    type Swap = (&'static str, &'static str);
    const SAME: Swap = ("", "");
    let cases: [(&str, Swap, Swap, &[&str]); 8] = [
        (
            "count in the list",
            ("Two known", "Three known"),
            SAME,
            &[README_LIST, "says 3 open but names 2"],
        ),
        (
            "count in the FAQ",
            ("(two are", "(one is"),
            SAME,
            &[README_FAQ, "says 1 open but names 2"],
        ),
        (
            "id in the list",
            ("flask\n  `aaaaaaaaaaa1`", "flask\n  `fffffffffff6`"),
            SAME,
            &["`fffffffffff6` is open in [README.md, \"known", README_FAQ],
        ),
        (
            "id in the FAQ",
            ("and vscode `bbbbbbbbbbb2`", "and vscode `fffffffffff6`"),
            SAME,
            &["`bbbbbbbbbbb2`", "but not in [README.md, \"Does it get"],
        ),
        (
            "new one in the benchmark",
            SAME,
            (
                "| Mergiraf 0.20.0 | false clean | microsoft/vscode `ddddddddddd4`",
                "| Yonk | false clean | microsoft/vscode `ddddddddddd4`",
            ),
            &["`ddddddddddd4` is open in [docs/BENCHMARK.md] but not in [README.md"],
        ),
        (
            "closed in the benchmark",
            SAME,
            (
                "## Agent PRs",
                "**A false clean merge is closed.** `aaaaaaaaaaa1`\n\n## Agent PRs",
            ),
            &["`aaaaaaaaaaa1`", "but not in [docs/BENCHMARK.md]"],
        ),
        (
            "count in the benchmark",
            SAME,
            ("merges: one open.** On", "merges: two open.** On"),
            &["docs/BENCHMARK.md: says 2 open but names 1"],
        ),
        (
            "reworded list",
            (
                "Two known false clean merges are open",
                "Some merges are wrong",
            ),
            SAME,
            &[README_LIST, "not found"],
        ),
    ];
    for (name, in_readme, in_benchmark, parts) in cases {
        let swap = |text: &str, (from, to): Swap| {
            assert!(text.contains(from), "{name}: sample lacks {from:?}");
            if from.is_empty() {
                text.to_string()
            } else {
                text.replace(from, to)
            }
        };
        let problems = open_false_clean_problems(
            &swap(SAMPLE_README, in_readme),
            &swap(SAMPLE_BENCHMARK, in_benchmark),
        );
        assert!(
            problems.iter().any(|p| parts.iter().all(|s| p.contains(s))),
            "{name}: no message with {parts:?} in {problems:#?}"
        );
    }
}
