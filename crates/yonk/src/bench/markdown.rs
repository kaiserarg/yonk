//! `yonk bench --markdown RUN.json`: the headline table of
//! `docs/BENCHMARK.md`, rendered from a benchmark run, so the published
//! numbers come from a run and never from hand edits.
//!
//! The input is a multi-repo run (the public `bench/latest.json`: `repos[]`
//! with `repo`, `head`, `merges`, `git_conflicts`, `removed`, `added`, an
//! optional `caught_breaks` and `clean_merges_refused` (0 when absent: runs
//! from before they existed),
//! and `false_clean_merges_known[]` with `repo`), or a single `yonk bench
//! --json` document, read as one repo. Totals are summed from the rows, not
//! copied from the run's own `totals`.
//!
//! "Added by Yonk" counts false conflicts only; "Caught breaks" counts the
//! files Yonk conflicted on where git's clean merge has a broken reference
//! (`MergeRecord::caught_break_files`), which are wanted conflicts. "Clean
//! merges refused" says how many of "Added by Yonk" the merge driver
//! refused to merge cleanly on structure alone (`clean_merges_refused`,
//! such as an edit against a delete).
//! "Of which by the bump rule" (`removed_by_bump`, 0 when absent) says how
//! many of "Removed by Yonk" came only from taking the higher version of a
//! dependency bumped on both sides; the column is shown only when some row
//! has one, so runs without bump removals render as before.
//!
//! In `docs/BENCHMARK.md` the generated block sits between
//! `<!-- bench-table: PATH -->` and `<!-- /bench-table -->`, where PATH (from
//! the repository root) is the committed JSON it is rendered from. The
//! `bench_table_drift` test fails when the block differs from the rendering;
//! `UPDATE_BENCH_TABLE=1 cargo test -p yonk --bin yonk bench_table` rewrites it.

use std::path::Path;

use anyhow::{bail, Context, Result};
use serde_json::Value;

/// One row of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub repo: String,
    pub head: Option<String>,
    pub merges: u64,
    pub git_conflicts: u64,
    pub removed: u64,
    /// Of `removed`, the conflicts removed only by the version-bump rule
    /// (`removed_by_bump`, 0 when absent).
    pub removed_by_bump: u64,
    pub added: u64,
    /// Conflicts Yonk added where git's clean result has a broken reference.
    pub caught_breaks: u64,
    /// Of `added`, the clean merges the driver refused on structure alone.
    pub clean_merges_refused: u64,
    pub false_cleans: u64,
}

/// What the table is rendered from.
#[derive(Debug, Default)]
pub struct Table {
    /// `timestamp`, `yonk_main` and `limit` of the run, when present.
    pub timestamp: Option<String>,
    pub yonk: Option<String>,
    pub limit: Option<u64>,
    pub rows: Vec<Row>,
}

pub fn load(path: &Path) -> Result<Table> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let doc: Value = serde_json::from_str(&text)
        .with_context(|| format!("parsing {} as JSON", path.display()))?;
    Table::from_json(&doc).with_context(|| format!("reading the benchmark run {}", path.display()))
}

/// `key` as an integer, 0 when absent (a field newer than some runs).
fn int_or_0(v: &Value, key: &str) -> Result<u64> {
    if v.get(key).is_none() {
        return Ok(0);
    }
    int(v, key)
}

fn int(v: &Value, key: &str) -> Result<u64> {
    v.get(key)
        .with_context(|| format!("`{key}` is missing"))?
        .as_u64()
        .with_context(|| format!("`{key}` is not a non-negative integer"))
}

impl Table {
    pub fn from_json(doc: &Value) -> Result<Table> {
        let mut t = Table {
            timestamp: doc
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_owned),
            yonk: doc
                .get("yonk_main")
                .and_then(Value::as_str)
                .map(str::to_owned),
            limit: doc.get("limit").and_then(Value::as_u64),
            rows: Vec::new(),
        };
        let false_cleans = match doc.get("false_clean_merges_known") {
            None => Vec::new(),
            Some(Value::Array(list)) => list
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    f.get("repo").and_then(Value::as_str).with_context(|| {
                        format!("false_clean_merges_known[{i}]: `repo` is missing")
                    })
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => bail!("`false_clean_merges_known` is not an array"),
        };
        let count = |repo: &str| false_cleans.iter().filter(|r| **r == repo).count() as u64;
        if let Some(repos) = doc.get("repos") {
            let Some(repos) = repos.as_array() else {
                bail!("`repos` is not an array");
            };
            for (i, r) in repos.iter().enumerate() {
                let repo = r
                    .get("repo")
                    .and_then(Value::as_str)
                    .with_context(|| format!("repos[{i}]: `repo` is missing"))?;
                let ctx = || format!("repo {repo}");
                t.rows.push(Row {
                    repo: repo.to_owned(),
                    head: r.get("head").and_then(Value::as_str).map(str::to_owned),
                    merges: int(r, "merges").with_context(ctx)?,
                    git_conflicts: int(r, "git_conflicts").with_context(ctx)?,
                    removed: int(r, "removed").with_context(ctx)?,
                    removed_by_bump: int_or_0(r, "removed_by_bump").with_context(ctx)?,
                    added: int(r, "added").with_context(ctx)?,
                    caught_breaks: int_or_0(r, "caught_breaks").with_context(ctx)?,
                    clean_merges_refused: int_or_0(r, "clean_merges_refused").with_context(ctx)?,
                    false_cleans: count(repo),
                });
            }
        } else if let Some(s) = doc.get("summary") {
            let repo = doc.get("repo").and_then(Value::as_str).unwrap_or(".");
            t.rows.push(Row {
                repo: repo.to_owned(),
                head: None,
                merges: int(s, "merges").context("summary")?,
                git_conflicts: int(s, "git_conflicts").context("summary")?,
                removed: int(s, "conflicts_removed").context("summary")?,
                removed_by_bump: int_or_0(s, "removed_by_bump").context("summary")?,
                added: int(s, "conflicts_added").context("summary")?,
                caught_breaks: int_or_0(s, "caught_breaks").context("summary")?,
                clean_merges_refused: int_or_0(s, "clean_merges_refused").context("summary")?,
                false_cleans: count(repo),
            });
        } else {
            bail!("neither a `repos` array (benchmark run) nor a `summary` (yonk bench --json)");
        }
        Ok(t)
    }

    /// The markdown: a one-line caption naming the run, then the table with
    /// a bold totals row. Ends with a newline.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut caption = Vec::new();
        if let Some(ts) = &self.timestamp {
            caption.push(format!("run `{ts}`"));
        }
        if let Some(y) = &self.yonk {
            caption.push(format!("Yonk `{y}`"));
        }
        if let Some(l) = self.limit {
            caption.push(format!("`yonk bench --limit {l}`"));
        }
        if !caption.is_empty() {
            out.push_str(&format!("Generated from {}.\n\n", caption.join(", ")));
        }
        // The bump column only when the bump rule removed something, so
        // runs without bumps keep their table (bead yonk-slg.53).
        let bumps = self.rows.iter().any(|r| r.removed_by_bump > 0);
        out.push_str("| Repo (HEAD) | Merges | Git conflicts (files) | Removed by Yonk |");
        if bumps {
            out.push_str(" Of which by the bump rule |");
        }
        out.push_str(
            " Added by Yonk | Clean merges refused | Caught breaks | Known false clean merges |\n",
        );
        out.push_str(if bumps {
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|\n"
        } else {
            "|---|---:|---:|---:|---:|---:|---:|---:|\n"
        });
        let mut total = [0u64; 8];
        for r in &self.rows {
            let name = md_escape(&r.repo);
            let repo = match &r.head {
                Some(h) => format!("{name} (`{}`)", h.get(..10).unwrap_or(h)),
                None => name,
            };
            let cells = [
                r.merges,
                r.git_conflicts,
                r.removed,
                r.removed_by_bump,
                r.added,
                r.clean_merges_refused,
                r.caught_breaks,
                r.false_cleans,
            ];
            for (t, c) in total.iter_mut().zip(cells) {
                *t = t.saturating_add(c);
            }
            out.push_str(&format!("| {repo} |"));
            for (i, c) in cells.into_iter().enumerate() {
                if i != BUMP_CELL || bumps {
                    out.push_str(&format!(" {} |", thousands(c)));
                }
            }
            out.push('\n');
        }
        out.push_str("| **Total** |");
        for (i, c) in total.into_iter().enumerate() {
            if i != BUMP_CELL || bumps {
                out.push_str(&format!(" **{}** |", thousands(c)));
            }
        }
        out.push('\n');
        out
    }
}

/// The index of the `removed_by_bump` cell in a row's numbers.
const BUMP_CELL: usize = 3;

/// Keeps a repo name from breaking the table.
fn md_escape(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

/// `1500` -> `"1,500"`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Marker lines of the generated block in `docs/BENCHMARK.md` (read only by
/// the drift test).
#[cfg(test)]
const BEGIN_PREFIX: &str = "<!-- bench-table:";
#[cfg(test)]
const END: &str = "<!-- /bench-table -->";

/// The generated block of `doc`: the source path named by the begin marker,
/// and the byte range of the lines strictly between the markers.
#[cfg(test)]
fn find_block(doc: &str) -> Result<(String, usize, usize)> {
    let mut offset = 0;
    let mut start: Option<(String, usize)> = None;
    for line in doc.split_inclusive('\n') {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix(BEGIN_PREFIX) {
            if start.is_some() {
                bail!("two bench-table begin markers");
            }
            let Some(path) = rest.strip_suffix("-->").map(str::trim) else {
                bail!("bench-table marker does not end with -->");
            };
            if path.is_empty() {
                bail!("bench-table marker names no JSON file");
            }
            start = Some((path.to_owned(), offset + line.len()));
        } else if t == END {
            let Some((path, s)) = start else {
                bail!("{END} without a begin marker");
            };
            return Ok((path, s, offset));
        }
        offset += line.len();
    }
    bail!("no complete bench-table marker pair")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        crate::test_support::manifest_dir().join("../..")
    }

    #[test]
    fn bench_table_snapshot() {
        let t = load(&root().join("crates/yonk/tests/fixtures/bench-compare/old.json")).unwrap();
        assert_eq!(
            t.render(),
            "\
Generated from run `20261212T125118Z`, Yonk `7adab79`, `yonk bench --limit 300`.

| Repo (HEAD) | Merges | Git conflicts (files) | Removed by Yonk | Added by Yonk | Clean merges refused | Caught breaks | Known false clean merges |
|---|---:|---:|---:|---:|---:|---:|---:|
| expressjs/express (`43fca52d28`) | 300 | 350 | 11 | 2 | 0 | 0 | 1 |
| pallets/flask (`49943b5a94`) | 300 | 78 | 0 | 0 | 0 | 0 | 0 |
| chartjs/Chart.js (`027cc91d6e`) | 300 | 47 | 0 | 0 | 0 | 0 | 0 |
| nestjs/nest (`bfebc75880`) | 300 | 128 | 7 | 0 | 0 | 0 | 1 |
| prometheus/prometheus (`d1b193ef81`) | 300 | 34 | 3 | 0 | 0 | 0 | 1 |
| **Total** | **1,500** | **637** | **21** | **2** | **0** | **0** | **3** |
"
        );
    }

    /// The block in docs/BENCHMARK.md is the rendering of the JSON its
    /// marker names. `UPDATE_BENCH_TABLE=1` rewrites it.
    #[test]
    fn bench_table_drift() {
        let doc_path = root().join("docs/BENCHMARK.md");
        let doc = std::fs::read_to_string(&doc_path).unwrap();
        let (src, s, e) = find_block(&doc).unwrap();
        let want = load(&root().join(&src)).unwrap().render();
        if doc[s..e] == want {
            return;
        }
        if std::env::var_os("UPDATE_BENCH_TABLE").is_some() {
            let new = format!("{}{want}{}", &doc[..s], &doc[e..]);
            std::fs::write(&doc_path, new).unwrap();
            return;
        }
        panic!(
            "docs/BENCHMARK.md's bench-table block is out of date with {src}; \
             run `UPDATE_BENCH_TABLE=1 cargo test -p yonk --bin yonk bench_table`.\n\
             want:\n{want}\nhave:\n{}",
            &doc[s..e]
        );
    }

    /// The headline table is rendered from the committed public run,
    /// `bench/latest.json`, not from a test fixture.
    #[test]
    fn bench_table_marker_names_the_committed_public_run() {
        let doc = std::fs::read_to_string(root().join("docs/BENCHMARK.md")).unwrap();
        let (src, _, _) = find_block(&doc).unwrap();
        assert_eq!(src, "bench/latest.json");
        let t = load(&root().join(&src)).unwrap();
        assert!(t.timestamp.is_some(), "bench/latest.json names its run");
        assert!(!t.rows.is_empty(), "bench/latest.json has repo rows");
    }

    /// The committed public run comes from one Yonk build: all 20 repos ok,
    /// no per-repo reruns spliced in (bead yonk-dpa4).
    #[test]
    fn latest_json_is_one_build_of_all_repos() {
        let text = std::fs::read_to_string(root().join("bench/latest.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let repos = v["repos"].as_array().unwrap();
        assert_eq!(repos.len(), 20);
        for r in repos {
            assert_eq!(r["status"], "ok", "{} is not ok", r["name"]);
        }
        let main = v["yonk_main"].as_str().unwrap();
        assert!(!main.contains("rerun"), "yonk_main mixes builds: {main}");
    }

    #[test]
    fn totals_are_summed_from_rows_and_numbers_get_separators() {
        let t = Table::from_json(&json!({
            "repos": [
                {"repo": "a/b", "merges": 999, "git_conflicts": 1000, "removed": 1, "added": 0},
                {"repo": "c|d", "merges": 1, "git_conflicts": 234567, "removed": 2, "added": 3, "caught_breaks": 4, "clean_merges_refused": 2},
            ],
            "totals": {"merges": 1},
        }))
        .unwrap();
        let md = t.render();
        assert!(!md.starts_with("Generated"), "no caption without run info");
        assert!(
            md.contains("| a/b | 999 | 1,000 | 1 | 0 | 0 | 0 | 0 |\n"),
            "{md}"
        );
        assert!(
            md.contains("| c\\|d | 1 | 234,567 | 2 | 3 | 2 | 4 | 0 |\n"),
            "{md}"
        );
        assert!(
            md.ends_with(
                "| **Total** | **1,000** | **235,567** | **3** | **3** | **2** | **4** | **0** |\n"
            ),
            "{md}"
        );
    }

    #[test]
    fn a_single_bench_json_document_is_one_row() {
        let t = Table::from_json(&json!({
            "version": 1,
            "summary": {"merges": 10, "git_conflicts": 4, "conflicts_removed": 1, "conflicts_added": 1, "caught_breaks": 4, "clean_merges_refused": 1},
            "merges": [],
        }))
        .unwrap();
        assert_eq!(t.rows.len(), 1);
        let md = t.render();
        assert!(
            md.contains("| Added by Yonk | Clean merges refused | Caught breaks |"),
            "{md}"
        );
        assert!(md.contains("| . | 10 | 4 | 1 | 1 | 1 | 4 | 0 |\n"), "{md}");
    }

    /// The bump column appears only when some row has a bump removal.
    #[test]
    fn bump_column_only_when_non_zero() {
        let without = Table::from_json(&json!({
            "summary": {"merges": 2, "git_conflicts": 2, "conflicts_removed": 2, "conflicts_added": 0, "removed_by_bump": 0},
        }))
        .unwrap()
        .render();
        assert!(!without.contains("bump rule"), "{without}");
        assert!(
            without.contains("| . | 2 | 2 | 2 | 0 | 0 | 0 | 0 |\n"),
            "{without}"
        );
        let with = Table::from_json(&json!({
            "repos": [
                {"repo": "a/b", "merges": 5, "git_conflicts": 4, "removed": 3, "removed_by_bump": 1, "added": 0},
                {"repo": "c/d", "merges": 5, "git_conflicts": 2, "removed": 1, "added": 1},
            ],
        }))
        .unwrap()
        .render();
        assert!(
            with.contains("| Removed by Yonk | Of which by the bump rule | Added by Yonk |"),
            "{with}"
        );
        assert!(
            with.contains("|---|---:|---:|---:|---:|---:|---:|---:|---:|\n"),
            "{with}"
        );
        assert!(
            with.contains("| a/b | 5 | 4 | 3 | 1 | 0 | 0 | 0 | 0 |\n"),
            "{with}"
        );
        assert!(
            with.contains("| c/d | 5 | 2 | 1 | 0 | 1 | 0 | 0 | 0 |\n"),
            "{with}"
        );
        assert!(
            with.ends_with(
                "| **Total** | **10** | **6** | **4** | **1** | **1** | **0** | **0** | **0** |\n"
            ),
            "{with}"
        );
    }

    #[test]
    fn bad_input_is_an_error() {
        for doc in [
            json!({}),
            json!({"repos": {}}),
            json!({"repos": [{"repo": "a", "merges": 1, "git_conflicts": 1, "removed": 1}]}),
            json!({"repos": [], "false_clean_merges_known": [{}]}),
            json!({"repos": [{"repo": "a", "merges": 1, "git_conflicts": 1, "removed": 1, "added": 0, "caught_breaks": "x"}]}),
            json!({"repos": [{"repo": "a", "merges": 1, "git_conflicts": 1, "removed": 1, "added": 0, "clean_merges_refused": -1}]}),
        ] {
            assert!(Table::from_json(&doc).is_err(), "{doc}");
        }
        assert!(load(Path::new("/nonexistent/run.json")).is_err());
    }

    #[test]
    fn markers() {
        let doc = "a\n<!-- bench-table: x/run.json -->\nold\n<!-- /bench-table -->\nb\n";
        let (src, s, e) = find_block(doc).unwrap();
        assert_eq!(src, "x/run.json");
        assert_eq!(&doc[s..e], "old\n");
        for bad in [
            "no markers\n",
            "<!-- bench-table: x -->\nno end\n",
            "<!-- /bench-table -->\n",
            "<!-- bench-table: -->\n<!-- /bench-table -->\n",
        ] {
            assert!(find_block(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn thousands_separators() {
        for (n, s) in [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (1_234_567, "1,234,567"),
        ] {
            assert_eq!(thousands(n), s);
        }
    }
}
