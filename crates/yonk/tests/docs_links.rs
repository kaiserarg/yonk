//! Docs link checks.
//!
//! - `docs_relative_links_resolve`: every relative link in `README.md` and
//!   `docs/*.md` points at a file or directory that exists, and every
//!   `#anchor` (on the same page or on another Markdown file) matches a
//!   heading there, using GitHub's heading slugs.
//! - `comparison_has_sources`: every row of every table in
//!   `docs/COMPARISON.md` has at least one link, so each claim is sourced.
//! - `comparison_feature_cells_have_sources`: every cell of its feature table
//!   has a link, not just every row.
//! - `comparison_covers_aura_and_origin`: Aura has a column and a section,
//!   Origin has a section sourced only from Cursor's own pages, and neither
//!   has benchmark numbers.
//! - `comparison_languages_cell_matches_the_packs`: the Yonk cell of the
//!   languages row names every registered language pack.
//! - `comparison_semantic_checks_cell_matches_the_code`: the Yonk cell of the
//!   semantic-checks row matches what the driver and `yonk setup` do.
//!
//! Links inside fenced code blocks and inline code spans are ignored, as are
//! absolute URLs (`https:`, `mailto:` and so on). No network access.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

/// `README.md` and every `docs/*.md`, as repo-relative paths.
fn doc_files() -> Vec<PathBuf> {
    let root = repo_root();
    let mut files = vec![PathBuf::from("README.md")];
    let mut docs: Vec<PathBuf> = std::fs::read_dir(root.join("docs"))
        .expect("read docs/")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .map(|p| PathBuf::from("docs").join(p.file_name().expect("file name")))
        .collect();
    docs.sort();
    files.extend(docs);
    files
}

/// The Markdown text with fenced code blocks blanked out and inline code
/// spans removed, line by line (so line numbers stay right).
fn prose_lines(md: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence: Option<String> = None;
    for line in md.lines() {
        let trimmed = line.trim_start();
        let marker: String = trimmed
            .chars()
            .take_while(|&c| c == '`' || c == '~')
            .collect();
        if let Some(open) = &fence {
            if marker.len() >= open.len() && marker.starts_with(&open[..1]) {
                fence = None;
            }
            out.push(String::new());
            continue;
        }
        if marker.len() >= 3 && (marker.starts_with("```") || marker.starts_with("~~~")) {
            fence = Some(marker);
            out.push(String::new());
            continue;
        }
        out.push(strip_code_spans(line));
    }
    out
}

/// Remove inline code spans (`` `x` ``, ``` ``x`` ```) from one line.
fn strip_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let ticks = after.chars().take_while(|&c| c == '`').count();
        let delim = &after[..ticks];
        let body = &after[ticks..];
        match body.find(delim) {
            Some(end) => rest = &body[end + ticks..],
            None => {
                // Unclosed: keep the rest as text.
                out.push_str(after);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Targets of inline links and images (`[text](target)`) on one line.
fn link_targets(line: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("](") {
        let after = &rest[i + 2..];
        // Balance parentheses inside the target.
        let mut depth = 0usize;
        let mut end = None;
        for (j, c) in after.char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = Some(j);
                    break;
                }
                ')' => depth -= 1,
                _ => {}
            }
        }
        let Some(end) = end else { break };
        let raw = after[..end].trim();
        // Drop an optional title: `(path "Title")`.
        let target = raw.split_whitespace().next().unwrap_or("");
        let target = target.trim_start_matches('<').trim_end_matches('>');
        targets.push(target.to_string());
        rest = &after[end + 1..];
    }
    targets
}

fn is_external(target: &str) -> bool {
    let scheme: String = target
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        .collect();
    !scheme.is_empty() && target[scheme.len()..].starts_with(':')
}

/// GitHub's anchor for a heading text: lowercase, drop everything but
/// letters, digits, spaces, `-` and `_`, then spaces to `-`.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// All anchors a Markdown file defines (ATX headings, with GitHub's `-1`,
/// `-2` suffixes for repeats, plus explicit `<a id=...>` / `name=` anchors).
fn anchors(md: &str) -> HashSet<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = HashSet::new();
    let mut fence = false;
    for line in md.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            let text = t[hashes..].trim().trim_end_matches('#').trim();
            // Inline code keeps its text; link syntax keeps its label.
            let text = text.replace('`', "");
            let base = slug(&text);
            let n = seen.entry(base.clone()).or_insert(0);
            let anchor = if *n == 0 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            *n += 1;
            out.insert(anchor);
        }
        for key in ["id=\"", "name=\""] {
            let mut rest = line;
            while let Some(i) = rest.find(key) {
                let after = &rest[i + key.len()..];
                if let Some(end) = after.find('"') {
                    out.insert(after[..end].to_string());
                    rest = &after[end..];
                } else {
                    break;
                }
            }
        }
    }
    out
}

/// Check every relative link of one doc; returns the errors.
fn check_doc(root: &Path, rel: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join(rel))
        .unwrap_or_else(|e| panic!("reading {}: {e}", rel.display()));
    let dir = rel.parent().unwrap_or(Path::new(""));
    let mut errors = Vec::new();
    for (n, line) in prose_lines(&text).iter().enumerate() {
        for target in link_targets(line) {
            if target.is_empty() || is_external(&target) {
                continue;
            }
            let (path_part, anchor) = match target.split_once('#') {
                Some((p, a)) => (p, Some(a)),
                None => (target.as_str(), None),
            };
            let path_part = path_part.split('?').next().unwrap_or("");
            let where_ = format!("{}:{}: `{target}`", rel.display(), n + 1);
            let (file, file_text) = if path_part.is_empty() {
                (rel.to_path_buf(), Some(text.clone()))
            } else {
                let file = if let Some(abs) = path_part.strip_prefix('/') {
                    PathBuf::from(abs)
                } else {
                    dir.join(path_part)
                };
                let full = root.join(&file);
                if !full.exists() {
                    errors.push(format!("{where_}: {} does not exist", file.display()));
                    continue;
                }
                (file, std::fs::read_to_string(&full).ok())
            };
            let Some(anchor) = anchor.filter(|a| !a.is_empty()) else {
                continue;
            };
            if file.extension().map_or(true, |e| e != "md") {
                continue; // Anchors into source files (#L10) are not checked.
            }
            let defined = anchors(file_text.as_deref().unwrap_or(""));
            if !defined.contains(anchor) {
                errors.push(format!(
                    "{where_}: no heading #{anchor} in {}",
                    file.display()
                ));
            }
        }
    }
    errors
}

#[test]
fn docs_relative_links_resolve() {
    let root = repo_root();
    let files = doc_files();
    assert!(
        files.iter().any(|f| f.ends_with("COMPARISON.md")),
        "docs/COMPARISON.md is missing"
    );
    let errors: Vec<String> = files.iter().flat_map(|f| check_doc(&root, f)).collect();
    assert!(errors.is_empty(), "broken links:\n{}", errors.join("\n"));
}

/// Rows of every table in a Markdown file: (line number, cells), skipping
/// header and separator rows.
fn table_rows(md: &str) -> Vec<(usize, Vec<String>)> {
    let lines: Vec<&str> = md.lines().collect();
    let is_row = |l: &str| l.trim_start().starts_with('|');
    let is_sep = |l: &str| {
        let t = l.trim();
        t.starts_with('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
    };
    let mut rows = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !is_row(line) || is_sep(line) {
            continue;
        }
        // A header is the row right before a separator.
        if lines.get(i + 1).is_some_and(|next| is_sep(next)) {
            continue;
        }
        let cells = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(|c| c.trim().to_string())
            .collect();
        rows.push((i + 1, cells));
    }
    rows
}

#[test]
fn comparison_has_sources() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md"))
        .expect("read docs/COMPARISON.md");
    let rows = table_rows(&text);
    assert!(rows.len() >= 8, "expected the feature table, got {rows:?}");
    let has_link = |s: &str| !link_targets(&strip_code_spans(s)).is_empty();
    let unsourced: Vec<String> = rows
        .iter()
        .filter(|(_, cells)| !cells.iter().any(|c| has_link(c)))
        .map(|(n, cells)| format!("line {n}: {}", cells.join(" | ")))
        .collect();
    assert!(
        unsourced.is_empty(),
        "table rows without a source link:\n{}",
        unsourced.join("\n")
    );
    for name in [
        "Languages",
        "false clean merge",
        "Semantic checks",
        "Lockfile",
        "MCP",
        "Claims",
        "License",
        "Local or hosted",
    ] {
        assert!(
            rows.iter().any(|(_, c)| c[0].contains(name)),
            "feature table has no row for {name}"
        );
    }
}

/// The `## <heading>` section of a Markdown file, up to the next `## `.
fn section<'a>(md: &'a str, heading: &str) -> &'a str {
    let marker = format!("\n## {heading}\n");
    let start = md
        .find(&marker)
        .unwrap_or_else(|| panic!("no `## {heading}` section"))
        + 1;
    let rest = &md[start..];
    let end = rest[3..].find("\n## ").map_or(rest.len(), |i| i + 4);
    &rest[..end]
}

/// Problems in a table where every cell after the row label needs a link and
/// every row needs `columns` cells.
fn unsourced_cells(md: &str, columns: usize) -> Vec<String> {
    let mut errors = Vec::new();
    for (n, cells) in table_rows(md) {
        if cells.len() != columns {
            errors.push(format!(
                "row {:?} (line {n}): {} cells, expected {columns}",
                cells[0],
                cells.len()
            ));
        }
        for (col, cell) in cells.iter().enumerate().skip(1) {
            if link_targets(&strip_code_spans(cell)).is_empty() {
                errors.push(format!(
                    "row {:?} (line {n}), column {}: no link in {cell:?}",
                    cells[0],
                    col + 1
                ));
            }
        }
    }
    errors
}

/// The column names of the feature table.
fn feature_columns(feature_table: &str) -> Vec<&str> {
    let header = feature_table
        .lines()
        .find(|l| l.starts_with("| Feature |"))
        .expect("feature table header");
    header
        .trim()
        .trim_matches('|')
        .split('|')
        .map(str::trim)
        .collect()
}

#[test]
fn comparison_feature_cells_have_sources() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md")).expect("read");
    let table = section(&text, "Feature table");
    assert!(table_rows(table).len() >= 8, "feature table too small");
    let errors = unsourced_cells(table, feature_columns(table).len());
    assert!(
        errors.is_empty(),
        "feature-table cells without a source link:\n{}",
        errors.join("\n")
    );
}

#[test]
fn unsourced_cells_are_reported() {
    let table = "| F | A | B |\n| - | - | - |\n\
                 | ok | x ([s](u)) | none ([s](u)) |\n\
                 | bare | x ([s](u)) | none |\n\
                 | code | `[s](u)` | x ([s](u)) |\n\
                 | short | x ([s](u)) |\n";
    let errors = unsourced_cells(table, 3);
    assert_eq!(errors.len(), 3, "{errors:#?}");
    assert!(errors[0].contains("\"bare\"") && errors[0].contains("column 3"));
    assert!(errors[1].contains("\"code\"") && errors[1].contains("column 2"));
    assert!(errors[2].contains("\"short\"") && errors[2].contains("2 cells"));
}

/// Aura is a feature-table column and Cursor Origin a section (bead
/// yonk-ccmsd.1). Origin's facts come only from Cursor's own pages, and Aura
/// has no benchmark column until it is run on the same merges.
#[test]
fn comparison_covers_aura_and_origin() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md")).expect("read");
    let columns = feature_columns(section(&text, "Feature table"));
    assert!(columns.contains(&"Aura"), "no Aura column: {columns:?}");
    assert!(
        !columns.iter().any(|c| c.contains("Origin")),
        "Origin is a hosted forge, so it is a section, not a column: {columns:?}"
    );
    assert!(section(&text, "Aura").contains("Where Aura is ahead"));

    let origin = section(&text, "Cursor Origin");
    assert!(origin.contains("Where Origin is ahead"));
    let links: Vec<String> = origin
        .lines()
        .flat_map(|l| link_targets(&strip_code_spans(l)))
        .collect();
    assert!(!links.is_empty(), "the Origin section has no sources");
    for link in &links {
        assert!(
            ["https://cursor.com/", "https://forum.cursor.com/"]
                .iter()
                .any(|own| link.starts_with(own)),
            "Origin source is not one of Cursor's own pages: {link}"
        );
    }

    let bench_header = benchmark_section(&text)
        .lines()
        .find(|l| l.starts_with("| Benchmark |"))
        .expect("benchmark table header");
    assert!(
        !bench_header.contains("Aura") && !bench_header.contains("Origin"),
        "no benchmark column without a run on the same merges: {bench_header}"
    );
}

/// The Yonk cell of the languages row names every language Yonk merges entity
/// by entity, so a new pack cannot leave the page underselling it.
#[test]
fn comparison_languages_cell_matches_the_packs() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md")).expect("read");
    let table = section(&text, "Feature table");
    let yonk = feature_columns(table)
        .iter()
        .position(|c| *c == "Yonk")
        .expect("Yonk column");
    let rows = table_rows(table);
    let (_, cells) = rows
        .iter()
        .find(|(_, cells)| cells[0] == "Languages")
        .expect("languages row");
    let cell = strip_links(&cells[yonk]).to_lowercase();
    let named: HashSet<&str> = cell.split(|c: char| !c.is_alphanumeric()).collect();
    let missing: Vec<&str> = shipped_languages().filter(|l| !named.contains(l)).collect();
    assert!(missing.is_empty(), "languages not named: {missing:?}");
}

/// The names of the languages that yonk merges entity by entity.
fn shipped_languages() -> impl Iterator<Item = &'static str> {
    yonk_core::Language::all()
        .map(|l| l.name())
        // Only tests have this pack (feature `csharp`): what ships has not.
        .filter(|name| *name != "csharp")
}

/// So do the READMEs and the reference of `yonk merge --json`, each in the
/// one passage that lists the languages.
#[test]
fn language_lists_match_the_packs() {
    for (page, start, end) in [
        ("README.md", "**Which languages?**", "entity by"),
        (
            "crates/yonk-core/README.md",
            "Entity-level merging covers",
            "(tree-sitter)",
        ),
        ("docs/EMBEDDING.md", "| `language` |", " |\n"),
    ] {
        let text = std::fs::read_to_string(repo_root().join(page)).expect("read");
        let list = text
            .split_once(start)
            .and_then(|(_, rest)| rest.split_once(end))
            .unwrap_or_else(|| panic!("{page}: no list from {start:?} to {end:?}"))
            .0
            .to_lowercase();
        let named: HashSet<&str> = list.split(|c: char| !c.is_alphanumeric()).collect();
        let missing: Vec<&str> = shipped_languages().filter(|l| !named.contains(l)).collect();
        assert!(missing.is_empty(), "{page} doesn't name {missing:?}");
    }
}

/// The Yonk cell of the merge queue table names what the queue can do: each
/// `--method`, and the two places that check a pull request's approvals.
#[test]
fn comparison_queue_cells_match_the_queue() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md")).expect("read");
    let rows = table_rows(section(&text, "Merge queues"));
    let cell = |label: &str| {
        let row = rows.iter().find(|(_, cells)| cells[0] == label);
        let (_, cells) = row.unwrap_or_else(|| panic!("no row {label:?}"));
        cells.last().expect("the Yonk column").clone()
    };

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["queue", "run", "--help"])
        .output()
        .expect("yonk runs");
    let help = String::from_utf8_lossy(&out.stdout).into_owned();
    let methods = help
        .split_once("--method <METHOD>")
        .and_then(|(_, rest)| rest.split_once("[possible values: "))
        .and_then(|(_, rest)| rest.split_once(']'))
        .expect("`queue run --help` lists the methods")
        .0;
    let method = cell("Merge method");
    assert!(method.contains("--method"), "{method}");
    for name in methods.split(',').map(str::trim) {
        assert!(method.contains(name), "no method {name:?} in {method:?}");
    }

    let action = std::fs::read_to_string(repo_root().join("action/queue/action.yml"))
        .expect("read action.yml");
    let reviews = cell("Reviews and required checks");
    assert!(action.contains("\n  verify-entries:\n"));
    assert!(help.contains("--verify-cmd"));
    for name in ["approvals", "`verify-entries`", "`review` rule", "--verify-cmd"] {
        assert!(reviews.contains(name), "no {name:?} in {reviews:?}");
    }
}

/// No invented benchmark numbers: until docs/BENCHMARK.md exists, the
/// comparison says the head-to-head is pending. Once it exists, every number
/// in the comparison's benchmark table must appear in BENCHMARK.md, and the
/// weave and Mergiraf columns stay "pending" until BENCHMARK.md measures them.
#[test]
fn comparison_benchmark_waits_for_benchmark_doc() {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join("docs/COMPARISON.md")).expect("read");
    let bench_path = root.join("docs/BENCHMARK.md");
    if !bench_path.exists() {
        let row = text
            .lines()
            .find(|l| l.contains("on replayed real merges"))
            .expect("benchmark row");
        assert!(row.contains("Pending"), "benchmark row: {row}");
        return;
    }
    assert!(
        text.contains("BENCHMARK.md"),
        "the comparison must cite docs/BENCHMARK.md"
    );
    let bench = std::fs::read_to_string(bench_path).expect("read docs/BENCHMARK.md");
    let section = benchmark_section(&text);
    let rows = table_rows(section);
    assert!(!rows.is_empty(), "no benchmark table in docs/COMPARISON.md");
    let mut missing = Vec::new();
    for (n, cells) in &rows {
        assert_eq!(cells.len(), 5, "line {n}: expected 5 cells: {cells:?}");
        for cell in cells {
            for num in numbers(&strip_links(cell)) {
                if !bench.contains(&num) {
                    missing.push(format!("{num} (row {:?})", cells[0]));
                }
            }
        }
        for (col, tool) in [(2, "weave"), (3, "Mergiraf")] {
            if !bench.contains(tool) {
                assert!(
                    cells[col].contains("pending"),
                    "{tool} is not measured in BENCHMARK.md, so its cell must say pending: {:?}",
                    cells[col]
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "benchmark numbers not found in docs/BENCHMARK.md:\n{}",
        missing.join("\n")
    );
}

/// Once docs/BENCHMARK.md has the head-to-head run (bead yonk-slg.7.3), the
/// comparison's benchmark table fills the weave and Mergiraf cells from it
/// (bead yonk-sa6p): no cell says pending, each weave and Mergiraf cell cites
/// BENCHMARK.md, and the page says honestly where Yonk loses, including the
/// code-files row where Mergiraf removes more conflicts than Yonk.
#[test]
fn comparison_benchmark_fills_weave_and_mergiraf_from_head_to_head() {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join("docs/COMPARISON.md")).expect("read");
    let bench = std::fs::read_to_string(root.join("docs/BENCHMARK.md")).expect("read");
    if !bench.contains("### Where Yonk loses") {
        return;
    }
    let section = benchmark_section(&text);
    assert!(
        !section.to_lowercase().contains("pending"),
        "the head-to-head has landed, so no benchmark cell may say pending"
    );
    let rows = table_rows(section);
    assert!(rows.len() >= 5, "benchmark table too small: {rows:?}");
    for (n, cells) in &rows {
        for (col, tool) in [(2, "weave"), (3, "Mergiraf")] {
            assert!(
                cells[col].contains("](BENCHMARK.md#"),
                "line {n}: the {tool} cell must cite a BENCHMARK.md section: {:?}",
                cells[col]
            );
        }
    }
    // The code-files row: Mergiraf's number beats Yonk's, and the page says so.
    let (_, code) = rows
        .iter()
        .find(|(_, c)| c[0].starts_with("Code files"))
        .expect("code files row");
    let first = |cell: &str| -> u32 {
        numbers(&strip_links(cell))
            .first()
            .and_then(|n| n.replace(',', "").parse().ok())
            .unwrap_or_else(|| panic!("no number in {cell:?}"))
    };
    assert!(
        first(&code[3]) > first(&code[4]),
        "expected Mergiraf ahead of Yonk on code files: {code:?}"
    );
    assert!(
        section.contains("Where Yonk loses") && section.contains("(BENCHMARK.md#where-yonk-loses)"),
        "the benchmark section must say where Yonk loses and cite BENCHMARK.md"
    );
}

/// The comparison does not promise "never" a false clean merge while
/// docs/BENCHMARK.md records some: it must say so and cite the benchmark.
#[test]
fn comparison_does_not_overclaim_false_clean_merges() {
    let root = repo_root();
    let text = std::fs::read_to_string(root.join("docs/COMPARISON.md")).expect("read");
    let bench = std::fs::read_to_string(root.join("docs/BENCHMARK.md")).expect("read");
    if !bench.contains("**False clean merge**") {
        return;
    }
    let lower = text.to_lowercase();
    for claim in [
        "never producing a false clean merge",
        "never produces a false clean merge",
        "no false clean merges",
    ] {
        assert!(
            !lower.contains(claim),
            "COMPARISON.md still claims {claim:?}"
        );
    }
    let which = &text[text.find("## Which one should I use?").expect("section")..];
    let bullet = which
        .split("\n- ")
        .find(|b| b.contains("Many agents"))
        .expect("many-agents bullet");
    assert!(
        bullet.contains("false clean merges") && bullet.contains("BENCHMARK.md"),
        "the many-agents bullet must cite the measured false clean merges: {bullet}"
    );
}

/// The fixes for the two measured false clean merges (slg.13 and slg.14,
/// via slg.16) are on main, so the comparison no longer calls them unmerged.
#[test]
fn comparison_says_false_clean_merge_fixes_are_merged() {
    let text = std::fs::read_to_string(repo_root().join("docs/COMPARISON.md")).expect("read");
    let lower = text.to_lowercase();
    for stale in ["unmerged branch", "not yet merged"] {
        assert!(
            !lower.contains(stale),
            "COMPARISON.md still says the fixes are {stale:?}"
        );
    }
    let which = &text[text.find("## Which one should I use?").expect("section")..];
    let bullet = which
        .split("\n- ")
        .find(|b| b.contains("Many agents"))
        .expect("many-agents bullet");
    assert!(
        bullet.contains("fixed on main"),
        "the many-agents bullet must say both cases are fixed on main: {bullet}"
    );
    let row = text
        .lines()
        .find(|l| l.starts_with("| False clean merges among"))
        .expect("false clean merge row");
    assert!(row.contains("fixed on main"), "benchmark row: {row}");
}

/// The Yonk cell of the "Semantic checks after a merge" row says what the
/// merge flow does today (bead yonk-g96r): the driver gates Git's clean line
/// merge on the checks (`merge.rs`), prints the findings of a clean result it
/// keeps anyway on stderr (`merge_cmd.rs`), and `yonk setup` installs hooks that run
/// `yonk check` before a merge is committed (`setup.rs`). It must not claim
/// the driver does not report them, and the page must not say the fixes for
/// the benchmark's false clean merges are still on unmerged branches.
#[test]
fn comparison_semantic_checks_cell_matches_the_code() {
    let root = repo_root();
    let read = |rel: &str| {
        std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("reading {rel}: {e}"))
    };
    let text = read("docs/COMPARISON.md");
    let row = text
        .lines()
        .find(|l| l.starts_with("| Semantic checks after a merge |"))
        .expect("semantic checks row");
    let yonk = row
        .trim_end()
        .trim_end_matches('|')
        .rsplit(" | ")
        .next()
        .expect("Yonk cell");
    assert!(
        !yonk.contains("does not report them"),
        "stale Yonk cell: {yonk}"
    );
    let merge = read("crates/yonk-core/src/merge.rs");
    assert!(
        merge.contains("caught = breaks_parsed(lang") && merge.contains("if caught == 0 {"),
        "merge.rs no longer gates git's clean merge on the checks; update the cell"
    );
    assert!(
        yonk.contains("[merge.rs](../crates/yonk-core/src/merge.rs)"),
        "{yonk}"
    );
    let driver = read("crates/yonk/src/merge_cmd.rs");
    assert!(
        driver.contains("warn_breaks(logical") && driver.contains("f.kind.label(), f.message"),
        "merge_cmd.rs no longer prints the findings of a clean merge it keeps; update the cell"
    );
    assert!(
        yonk.contains("stderr") && yonk.contains("[merge_cmd.rs](../crates/yonk/src/merge_cmd.rs)"),
        "{yonk}"
    );
    let setup = read("crates/yonk/src/setup.rs");
    for hook in ["pre-merge-commit", "pre-commit", "post-merge"] {
        assert!(
            setup.contains(&format!("\"yonk check --hook {hook}")),
            "setup.rs no longer installs the {hook} hook; update the cell"
        );
        assert!(
            yonk.contains(&format!("`{hook}`")),
            "cell does not name {hook}: {yonk}"
        );
    }
    assert!(
        yonk.contains("[setup.rs](../crates/yonk/src/setup.rs)"),
        "{yonk}"
    );
    for stale in ["on unmerged branches", "branches not yet merged"] {
        assert!(!text.contains(stale), "COMPARISON.md still says {stale:?}");
    }
}

/// The `## Benchmark` section of a Markdown file.
fn benchmark_section(md: &str) -> &str {
    section(md, "Benchmark")
}

/// The text with each `[label](target)` reduced to its label, and inline
/// code spans and bead ids (`yonk-slg.7`) removed.
fn strip_links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("](") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        rest = after.find(')').map_or("", |j| &after[j + 1..]);
    }
    out.push_str(rest);
    strip_code_spans(&out.replace('[', ""))
        .split_whitespace()
        .filter(|w| !w.contains("yonk-"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Standalone numbers in a text (`1,500`, `637`, `1.1%`), without trailing
/// punctuation. Digits inside words (`yonk-9h9`) are not numbers.
fn numbers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut prev: Option<char> = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let starts = c.is_ascii_digit()
            && !prev.is_some_and(|p| p.is_alphanumeric() || matches!(p, '-' | '.' | ','));
        if starts {
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if d.is_ascii_digit() || matches!(d, ',' | '.' | '%') {
                    end = j + d.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            let num = text[i..end].trim_end_matches([',', '.']).to_string();
            prev = text[..end].chars().last();
            out.push(num);
            continue;
        }
        prev = Some(c);
    }
    out
}

#[test]
fn benchmark_number_helpers() {
    assert_eq!(
        numbers("637 files in 1,500 merges, 1.1%. Not yonk9 or a-3"),
        ["637", "1,500", "1.1%"]
    );
    assert_eq!(
        strip_links("7 removed ([BENCHMARK.md](BENCHMARK.md#2026-12-12-x)) pending (yonk-slg.7)"),
        "7 removed (BENCHMARK.md) pending"
    );
    let md = "# T\n\n## Benchmark\n\n| a |\n| - |\n| 1 |\n\n## Next\n\n| 2 |\n";
    assert_eq!(table_rows(benchmark_section(md)).len(), 1);
}

#[test]
fn link_parser_cases() {
    // (line, expected targets)
    let cases: &[(&str, &[&str])] = &[
        ("[a](b.md) and [c](d.md#e)", &["b.md", "d.md#e"]),
        ("![img](x.png \"title\")", &["x.png"]),
        ("[f](https://x.y/a_(b))", &["https://x.y/a_(b)"]),
        ("no links [here]", &[]),
        ("`[code](nope.md)` [ok](yes.md)", &["yes.md"]),
    ];
    for (line, want) in cases {
        let got = link_targets(&strip_code_spans(line));
        assert_eq!(&got, want, "line: {line}");
    }
    assert_eq!(slug("Release asset contract"), "release-asset-contract");
    assert_eq!(slug("Yonk vs `git`: a.b!"), "yonk-vs-git-ab");
    assert!(is_external("https://a.b"));
    assert!(is_external("mailto:x@y"));
    assert!(!is_external("../a.md"));
    let a = anchors("# Top\n## Top\n```\n# not\n```\n");
    assert!(a.contains("top") && a.contains("top-1") && !a.contains("not"));
    let rows = table_rows("| h |\n| - |\n| [x](y) |\n| none |\n");
    assert_eq!(rows.len(), 2);
}

#[test]
fn checker_catches_broken_links() {
    let root = std::env::temp_dir().join(format!("yonk-docs-links-{}", std::process::id()));
    let docs = root.join("docs");
    std::fs::create_dir_all(&docs).expect("mkdir");
    std::fs::write(root.join("README.md"), "# Read me\n").expect("write");
    std::fs::write(
        docs.join("a.md"),
        "# Title\n\n[ok](../README.md#read-me) [self](#title) [dir](.)\n\
         [gone](missing.md) [bad](../README.md#nope) [badself](#nothing)\n\
         `[code](ignored.md)`\n```\n[fenced](ignored.md)\n```\n",
    )
    .expect("write");
    let errors = check_doc(&root, Path::new("docs/a.md"));
    std::fs::remove_dir_all(&root).ok();
    assert_eq!(errors.len(), 3, "{errors:#?}");
    assert!(errors[0].contains("missing.md"));
    assert!(errors[1].contains("#nope"));
    assert!(errors[2].contains("#nothing"));
}
