//! docs/BENCHMARK.md and bench/refused-clean/README.md quote
//! bench/refused-clean/results/summary.json, and the summary is the count of
//! the saved results and of verdicts.toml.

#[path = "../src/test_support.rs"]
mod test_support;

use serde_json::Value;

fn repo_file(path: &str) -> String {
    let full = test_support::manifest_dir().join("../..").join(path);
    std::fs::read_to_string(full)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .replace("\r\n", "\n")
}

fn json(path: &str) -> Value {
    serde_json::from_str(&repo_file(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn n(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or_else(|| panic!("{key} in {v}"))
}

/// `6479` as the documents write it, `6,479`.
fn thousands(v: u64) -> String {
    if v < 1000 {
        v.to_string()
    } else {
        format!("{},{:03}", v / 1000, v % 1000)
    }
}

#[test]
fn the_documents_quote_the_saved_result() {
    let summary = json("bench/refused-clean/results/summary.json");
    let total = &summary["total"];
    let row = |name: &str, r: &Value| {
        format!(
            "| {name} | {} | {} | {} | {} | {} | {} |",
            n(r, "replayed"),
            n(r, "files"),
            n(r, "refused"),
            n(r, "git_broke"),
            n(r, "yonk_wrong"),
            n(r, "unsure")
        )
    };
    let mut rows: Vec<String> = summary["repos"]
        .as_array()
        .expect("repos")
        .iter()
        .map(|r| row(r["repo"].as_str().expect("repo"), r))
        .collect();
    rows.push(row("**All**", total));

    let benchmark = repo_file("docs/BENCHMARK.md");
    let (_, section) = benchmark
        .split_once("## 2027-01-01: merges git called clean and yonk refused")
        .expect("the section in docs/BENCHMARK.md");
    let section = section.split("\n## ").next().unwrap();
    let readme = repo_file("bench/refused-clean/README.md");
    for (name, text) in [("docs/BENCHMARK.md", section), ("README.md", &readme)] {
        for row in &rows {
            assert!(text.contains(row.as_str()), "{name} lacks {row}");
        }
    }
    let files = thousands(n(total, "files"));
    for claim in [
        format!(
            "Of {files} files both sides changed, yonk refused {}",
            n(total, "refused")
        ),
        format!(
            "broken in {} ({} committed",
            n(total, "git_broke"),
            n(total, "repaired_later")
        ),
        format!(
            "yonk was wrong in {}, unsure {}.",
            n(total, "yonk_wrong"),
            n(total, "unsure")
        ),
    ] {
        let flat = section.replace('\n', " ");
        assert!(flat.contains(&claim), "docs/BENCHMARK.md lacks: {claim}");
    }
}

#[test]
fn the_summary_counts_the_saved_results_and_verdicts() {
    let summary = json("bench/refused-clean/results/summary.json");
    // verdicts.toml has one `key = "value"` per line.
    let verdicts = repo_file("bench/refused-clean/verdicts.toml");
    let (mut files, mut refused) = (0, 0);
    for repo in summary["repos"].as_array().expect("repos") {
        let name = repo["repo"].as_str().expect("repo");
        let doc = json(&format!(
            "bench/refused-clean/results/{}.json",
            name.replace('/', "-")
        ));
        let rows = doc["merges"]
            .as_array()
            .expect("merges")
            .iter()
            .flat_map(|m| m["files"].as_array().expect("files"));
        // A row is [path, git clean, yonk clean, ...].
        let (all, kept): (u64, u64) = rows.fold((0, 0), |(all, kept), r| {
            (all + 1, kept + u64::from(r[1] == true && r[2] == false))
        });
        assert_eq!(
            (all, kept),
            (n(repo, "files"), n(repo, "refused")),
            "{name}"
        );
        files += all;
        refused += kept;
        for kind in ["git_broke", "yonk_wrong", "unsure"] {
            let (of_repo, of_kind) = (
                format!("repo = \"{name}\"\n"),
                format!("\nkind = \"{kind}\"\n"),
            );
            let counted = verdicts
                .split("[[verdict]]")
                .filter(|v| v.contains(&of_repo) && v.contains(&of_kind))
                .count() as u64;
            assert_eq!(counted, n(repo, kind), "{name} {kind}");
        }
    }
    assert_eq!(files, n(&summary["total"], "files"));
    assert_eq!(refused, n(&summary["total"], "refused"));
}
