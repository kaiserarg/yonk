//! `yonk bench tokens` (bead yonk-5ns.5): the scenario runner on a fixture
//! repo. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;
#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::enospc;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const APP_TS: &str = "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = enospc::output_ok(
        Command::new("git")
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output(),
        "running git",
    );
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn commit(dir: &Path, rel: &str, text: &str, msg: &str) -> String {
    let p = dir.join(rel);
    enospc::io_ok(
        std::fs::create_dir_all(p.parent().unwrap()),
        "creating the fixture dirs",
    );
    enospc::io_ok(std::fs::write(p, text), "writing a test file");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"]).trim()[..12].to_string()
}

/// A repo whose newest commit changes only the README, so the runner must
/// skip it for the TypeScript commit before it.
fn fixture() -> (TempDir, String, String) {
    let dir = scratch("bench-tokens");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit(&dir, "src/app.ts", APP_TS, "app: add and sub");
    commit(&dir, "README.md", "# app\n", "docs: readme");
    let ts = commit(
        &dir,
        "src/app.ts",
        &format!(
            "{APP_TS}\nexport function mul(a: number, b: number): number {{\n  return a * b;\n}}\n"
        )
        .replace("a + b", "b + a"),
        "app: mul",
    );
    let docs = commit(&dir, "README.md", "# app\n\nMaths.\n", "docs: more readme");
    (dir, ts, docs)
}

/// Runs a private snapshot of yonk (it is also the merge driver of the
/// conflict scenarios), so a relink mid-test cannot flake it.
fn yonk(dir: &Path, args: &[&str]) -> Output {
    let bin = scratch("bench-tokens-bin");
    let snap = yonk_snapshot::YonkSnapshot::new(&bin);
    enospc::output_ok(
        Command::new(snap.path())
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(args)
            .output(),
        "running yonk bench tokens",
    )
}

/// A fresh scratch directory (the fallible [`TempDir::try_new`], bead
/// yonk-6tbj): a full disk is an environment error, not a panic about the
/// temp dir.
fn scratch(tag: &str) -> TempDir {
    enospc::io_ok(TempDir::try_new(tag), "creating a scratch dir")
}

/// Bead yonk-6tbj: `try_new` makes fresh, unique scratch dirs, and the
/// caller decides how a failure reads.
#[test]
fn try_new_makes_fresh_unique_scratch_dirs() {
    let a = scratch("bench-tokens-try");
    let b = scratch("bench-tokens-try");
    assert!(a.is_dir() && b.is_dir());
    assert_ne!(a.path(), b.path());
    let name = a.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        name.starts_with(&format!("yonk-bench-tokens-try-{}-", std::process::id())),
        "{name}"
    );
}

fn run_json(dir: &Path, args: &[&str]) -> Value {
    let out = yonk(dir, args);
    assert_eq!(
        out.status.code(),
        Some(0),
        "yonk {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn runs_every_scenario_on_a_fixture_repo_and_leaves_it_untouched() {
    let (dir, ts, _) = fixture();
    let before = git(&dir, &["status", "--porcelain"]);
    let doc = run_json(&dir, &["bench", "tokens", "--json"]);

    assert_eq!(doc["schema"], "yonk/bench-tokens");
    assert!(doc["method"].as_str().unwrap().contains("bytes / 4"));
    let repo = &doc["repos"][0];
    assert_eq!(repo["commit"], ts.as_str(), "skips the README-only commit");
    let names: Vec<&str> = repo["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "status",
            "log -20",
            "diff of a recent commit",
            "orient",
            "conflict read",
            "conflict resolve"
        ]
    );
    for s in repo["scenarios"].as_array().unwrap() {
        for side in ["git", "yonk"] {
            let t = s[side]["tokens"].as_u64().unwrap();
            let b = s[side]["bytes"].as_u64().unwrap();
            assert!(t > 0, "{} {side}: no tokens", s["name"]);
            assert!(
                t >= b.div_ceil(4) && t <= b.div_ceil(4) + 3,
                "{} {side}",
                s["name"]
            );
            let cmds = s[side]["commands"].as_array().unwrap();
            assert!(!cmds.is_empty(), "{} {side}: no commands", s["name"]);
        }
    }
    let diff = &repo["scenarios"][2];
    assert_eq!(diff["git"]["commands"][0], format!("git diff {ts}~1 {ts}"));
    assert_eq!(
        diff["yonk"]["commands"][0],
        format!("yonk diff {ts}~1..{ts}")
    );
    let resolve = &repo["scenarios"][5];
    assert_eq!(
        resolve["yonk"]["commands"][0],
        "yonk resolve src/cart.ts::total --with -"
    );

    // The temporary worktree is gone and the checkout is as it was.
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    assert_eq!(git(&dir, &["status", "--porcelain"]), before);
}

#[test]
fn commit_picks_where_to_look_and_markdown_renders_the_run() {
    let (dir, ts, docs) = fixture();
    let doc = run_json(&dir, &["bench", "tokens", ".", "--commit", &docs, "--json"]);
    assert_eq!(doc["repos"][0]["commit"], ts.as_str());

    let run = dir.join("run.json");
    enospc::io_ok(
        std::fs::write(&run, serde_json::to_string(&doc).unwrap()),
        "writing the run file",
    );
    let out = yonk(
        &dir,
        &["bench", "tokens", "--markdown", run.to_str().unwrap()],
    );
    assert_eq!(out.status.code(), Some(0));
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(
        md.starts_with("<!-- Generated by `yonk bench tokens --markdown"),
        "{md}"
    );
    assert!(md.contains(&format!("(commit `{ts}`)")), "{md}");
    assert!(md.contains("| conflict resolve |"), "{md}");
}

#[test]
fn a_repo_without_a_parsed_commit_is_an_error_not_a_panic() {
    let dir = scratch("bench-tokens-none");
    git(&dir, &["init", "-q", "-b", "main"]);
    commit(&dir, "README.md", "# x\n", "one");
    commit(&dir, "README.md", "# y\n", "two");
    let out = yonk(&dir, &["bench", "tokens"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("changes a file Yonk parses"), "{err}");
}

/// Ctrl-C mid-run (bead yonk-a4j0): the run exits 130 and leaves no temp
/// worktree, no `.git/worktrees` entry and no scratch dir behind. A `git`
/// shim on PATH holds `git log -5` (the orient scenario, inside the temp
/// worktree) until the test has sent SIGINT.
#[cfg(unix)]
#[test]
fn ctrl_c_mid_run_removes_the_temp_worktree() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    let (dir, _, _) = fixture();
    let before = git(&dir, &["status", "--porcelain"]);
    let shim = scratch("bench-tokens-shim");
    let tmp = scratch("bench-tokens-tmp");
    let real = enospc::output_ok(
        Command::new("sh").args(["-c", "command -v git"]).output(),
        "finding git on PATH",
    );
    let real = String::from_utf8(real.stdout).unwrap().trim().to_string();
    let marker = shim.join("held");
    let release = shim.join("release");
    enospc::io_ok(
        std::fs::write(
            shim.join("git"),
            format!(
                "#!/bin/sh\ncase \" $* \" in *' log -5 '*)\n  : > '{m}'\n  i=0; while [ ! -e '{r}' ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done ;;\nesac\nexec '{real}' \"$@\"\n",
                m = marker.display(),
                r = release.display(),
            ),
        ),
        "writing the git shim",
    );
    enospc::io_ok(
        std::fs::set_permissions(shim.join("git"), std::fs::Permissions::from_mode(0o755)),
        "making the git shim executable",
    );

    let bin = scratch("bench-tokens-bin");
    let snap = yonk_snapshot::YonkSnapshot::new(&bin);
    let path = format!(
        "{}:{}",
        shim.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut child = enospc::io_ok(
        Command::new(snap.path())
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", path)
            .env("TMPDIR", tmp.path())
            .args(["bench", "tokens", "--json"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn(),
        "starting yonk bench tokens",
    );

    let start = Instant::now();
    while !marker.exists() {
        let waited = enospc::io_ok(child.try_wait(), "waiting for yonk bench tokens");
        if let Some(status) = waited {
            let out = enospc::output_ok(child.wait_with_output(), "waiting for yonk bench tokens");
            panic!(
                "yonk exited {status} before orient: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "orient never ran"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Mid-run, the temp worktree is there.
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 2);
    rustix::process::kill_process(
        rustix::process::Pid::from_child(&child),
        rustix::process::Signal::INT,
    )
    .unwrap();
    // Let the held `git log -5` finish only after the signal has landed.
    std::thread::sleep(Duration::from_millis(200));
    enospc::io_ok(std::fs::write(&release, ""), "releasing the git shim");
    let out = enospc::output_ok(child.wait_with_output(), "waiting for yonk bench tokens");

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{err}");
    assert!(err.contains("interrupted"), "{err}");
    assert!(out.stdout.is_empty(), "no partial result on stdout");
    assert_eq!(git(&dir, &["worktree", "list"]).lines().count(), 1);
    let admin = dir.join(".git/worktrees");
    assert!(
        !admin.exists() || std::fs::read_dir(&admin).unwrap().next().is_none(),
        "a .git/worktrees entry is left"
    );
    let left: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "scratch left in TMPDIR: {left:?}");
    assert_eq!(git(&dir, &["status", "--porcelain"]), before);
}

fn repo_file(rel: &str) -> String {
    let path = test_support::manifest_dir().join("../..").join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The body rows of the first table in the README's "Token savings" section.
fn readme_token_rows(readme: &str) -> Vec<&str> {
    let (_, rest) = readme
        .split_once("\n## Token savings")
        .expect("README has a \"Token savings\" section");
    let section = rest.split("\n## ").next().unwrap();
    section
        .lines()
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .skip(2) // the header and its rule
        .collect()
}

/// `1234567` as `1,234,567`.
fn commas(n: f64) -> String {
    let digits = format!("{n:.0}");
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The README's token table as `bench/tokens/results.json` has it: medians
/// and totals of the first tokenizer (`o200k_base`), as in docs/bench/TOKENS.md.
fn token_rows(results: &Value) -> Vec<String> {
    let first = |pointer: &str| {
        results
            .pointer(&format!("{pointer}/0"))
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("results.json has no number at {pointer}/0"))
    };
    // Halves round up, as the README has them (126.5 is 127).
    let median = |group: &str, name: &str| first(&format!("/{group}/medians/{name}")).round();
    let fewer = |without: f64, with: f64| format!("{:.0}% fewer", (1.0 - with / without) * 100.0);
    let times = |without: f64, with: f64| format!("{:.0}x fewer", without / with);

    // A count of places, not of tokens: one number, not one per tokenizer.
    let edits = results
        .pointer("/refactor/median_sites")
        .and_then(Value::as_f64)
        .expect("results.json has a number at /refactor/median_sites");

    let merges: u64 = results["repos"]
        .as_array()
        .expect("results.json has repos")
        .iter()
        .map(|r| r["merges"].as_u64().expect("a repo has merges"))
        .sum();
    let git = first("/conflicts/all_conflicted_files/git_low");
    let yonk = first("/conflicts/all_conflicted_files/yonk_low");
    let (file, show) = (median("reads", "read_file"), median("reads", "yonk_show"));
    let (sites, rename) = (
        median("refactor", "sr_total"),
        median("refactor", "yonk_refactor"),
    );
    let (whole, replace) = (median("edits", "sr_whole"), median("edits", "yonk_edit"));
    let (small, patch) = (median("edits", "sr_small"), median("edits", "yonk_patch"));
    // "About even" is within 5% either way.
    let small_result = if (patch / small - 1.0).abs() <= 0.05 {
        "about even".to_string()
    } else {
        format!("**{}**", fewer(small, patch))
    };
    vec![
        format!(
            "| Resolve the conflicts in {} merges (hunks only) | {:.2}M | {:.2}M | **{}** |",
            commas(merges as f64),
            git / 1e6,
            yonk / 1e6,
            fewer(git, yonk)
        ),
        format!(
            "| Read one function (median) | {} (whole file) | {} (`yonk show`) | **{}** |",
            commas(file),
            commas(show),
            times(file, show)
        ),
        format!(
            "| Rename a function (median, {} edits) | {} (grep + an edit per site) | {} (`yonk refactor`) | **{}** |",
            commas(edits),
            commas(sites),
            commas(rename),
            times(sites, rename)
        ),
        format!(
            "| Rewrite a whole function (median) | {} (search-and-replace) | {} (`yonk edit replace`) | **{}** |",
            commas(whole),
            commas(replace),
            fewer(whole, replace)
        ),
        format!(
            "| Change one line inside a function (median) | {} (search-and-replace) | {} (`yonk edit patch`) | {small_result} |",
            commas(small),
            commas(patch)
        ),
        format!(
            "| Warn about a duplicate helper (median) | 0 | {} (radar hook) | costs tokens |",
            commas(median("dupes", "warning"))
        ),
    ]
}

/// Bead yonk-4uej6: a new token run must update the README's table too.
#[test]
fn readme_token_table_matches_results_json() {
    let results: Value = serde_json::from_str(&repo_file("bench/tokens/results.json")).unwrap();
    let readme = repo_file("README.md");
    let want = token_rows(&results);
    assert_eq!(
        readme_token_rows(&readme),
        want,
        "the README's \"Token savings\" table drifted from bench/tokens/results.json; \
         it should have these rows (and check the text under it):\n{}\n",
        want.join("\n")
    );
}

/// The check above has teeth: changing any result a row quotes changes that
/// row and no other.
#[test]
fn every_readme_token_row_follows_its_results() {
    let results: Value = serde_json::from_str(&repo_file("bench/tokens/results.json")).unwrap();
    let before = token_rows(&results);
    for (pointer, row) in [
        ("/repos/0/merges", 0),
        ("/conflicts/all_conflicted_files/git_low/0", 0),
        ("/conflicts/all_conflicted_files/yonk_low/0", 0),
        ("/reads/medians/read_file/0", 1),
        ("/reads/medians/yonk_show/0", 1),
        ("/refactor/median_sites", 2),
        ("/refactor/medians/sr_total/0", 2),
        ("/refactor/medians/yonk_refactor/0", 2),
        ("/edits/medians/sr_whole/0", 3),
        ("/edits/medians/yonk_edit/0", 3),
        ("/edits/medians/sr_small/0", 4),
        ("/edits/medians/yonk_patch/0", 4),
        ("/dupes/medians/warning/0", 5),
    ] {
        let mut changed = results.clone();
        let n = changed.pointer_mut(pointer).expect(pointer);
        *n = Value::from(n.as_f64().unwrap() as u64 * 2);
        let after = token_rows(&changed);
        let differ: Vec<usize> = (0..before.len())
            .filter(|&i| before[i] != after[i])
            .collect();
        assert_eq!(differ, [row], "{pointer}");
    }
}

/// Looks numbers up in `results.json`, by JSON pointer.
struct Numbers<'a>(&'a Value);

impl Numbers<'_> {
    fn at(&self, pointer: &str) -> f64 {
        self.0
            .pointer(pointer)
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("results.json has no number at {pointer}"))
    }

    /// The first tokenizer's count (`o200k_base`).
    fn o200k(&self, pointer: &str) -> f64 {
        self.at(&format!("{pointer}/0"))
    }

    /// A count with commas; halves round up.
    fn int(&self, pointer: &str) -> String {
        commas(self.at(pointer).round())
    }

    fn tok(&self, pointer: &str) -> String {
        commas(self.o200k(pointer).round())
    }

    fn repo_sum(&self, field: &str) -> String {
        let repos = self.0["repos"].as_array().expect("results.json has repos");
        let sum: u64 = repos
            .iter()
            .map(|r| r[field].as_u64().expect("a repo has the count"))
            .sum();
        commas(sum as f64)
    }
}

fn millions(n: f64) -> String {
    format!("{:.2}M", n / 1e6)
}

fn thousands(n: f64) -> String {
    format!("{:.0}k", n / 1e3)
}

/// Runs of white space as one space, so that line wraps don't matter.
fn unwrapped(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every table row and sentence of `docs/bench/TOKENS.md` that quotes a
/// number `results.json` has. Numbers it lacks (earlier runs, the 53 nest
/// merges) are not checked, nor are the 4 sites of a rename.
fn tokens_doc_quotes(results: &Value) -> Vec<String> {
    let n = Numbers(results);
    let kind = |k: &str, rest: &str| format!("/conflicts/removed_by_kind/{k}/{rest}");
    let count = |k: &str| n.int(&kind(k, "n"));
    let range = |kinds: &[&str], unit: fn(f64) -> String| {
        let sum = |end: &str| -> f64 {
            kinds
                .iter()
                .map(|k| n.o200k(&kind(k, &format!("totals/{end}"))))
                .sum()
        };
        format!("{} to {}", unit(sum("low")), unit(sum("high")))
    };
    let still_git = n.o200k("/conflicts/still_conflicted/git_hunk_tokens");
    let still_yonk = n.o200k("/conflicts/still_conflicted/yonk_hunk_tokens");
    let still_saved = (1.0 - still_yonk / still_git) * 100.0;
    let git_low = n.o200k("/conflicts/all_conflicted_files/git_low");
    let yonk_low = n.o200k("/conflicts/all_conflicted_files/yonk_low");
    let saved = n.o200k("/conflicts/all_conflicted_files/saved_share") * 100.0;
    let files = n.int("/conflicts/conflicted_files");
    let removed = n.int("/conflicts/removed_by_yonk");

    let read = |name: &str| n.tok(&format!("/reads/medians/{name}"));
    let read_total = |name: &str| n.o200k(&format!("/reads/totals/{name}"));
    let reads = n.int("/reads/n");
    let edits = n.int("/edits/n");
    let edit = |name: &str| n.tok(&format!("/edits/medians/{name}"));
    let edit_total = |name: &str| thousands(n.o200k(&format!("/edits/totals/{name}")));
    let tabs = n.int("/edits/tabs_drift_fails");
    let dedent = n.int("/edits/dedent_drift_fails");
    let patch_tabs = n.int("/edits/patch_tabs_drift_fails");
    let patch_dedent = n.int("/edits/patch_dedent_drift_fails");
    let small_times = n.o200k("/edits/yonk_vs_sr_small").round() as usize;
    let small_times = ["zero", "one", "two", "three", "four", "five", "six"]
        .get(small_times)
        .map_or_else(|| small_times.to_string(), |w| w.to_string());

    let renames = n.int("/refactor/n");
    let rename_median = |name: &str| n.o200k(&format!("/refactor/medians/{name}"));
    let rename_total = |name: &str| n.o200k(&format!("/refactor/totals/{name}"));
    let rename = n.tok("/refactor/medians/yonk_refactor");
    let vs = |name: &str| n.o200k(&format!("/refactor/{name}"));
    // "Over 100x" is the ratio rounded down to a hundred.
    let over = (rename_median("sr_total_with_reads") / rename_median("yonk_refactor") / 100.0)
        .floor()
        * 100.0;

    let fixed = |name: &str| n.tok(&format!("/overhead/{name}"));
    let every_session = [
        "skill_description",
        "agents_md_snippet",
        "mcp_tool_definitions",
    ]
    .iter()
    .map(|name| n.o200k(&format!("/overhead/{name}")))
    .sum::<f64>();

    let date = results["date"].as_str().expect("results.json has a date");
    let commit = results["yonk_commit"]
        .as_str()
        .expect("results.json has a commit");

    vec![
        // Method
        format!(
            "use {} functions and methods per repo (evenly spaced, two lines or more), {reads} in all",
            n.int("/settings/sample")
        ),
        format!(
            "context uses up to {} per repo, {} in all",
            n.int("/settings/context_sample"),
            n.int("/context/n")
        ),
        format!(
            "Renames use up to {} top-level functions per repo that have at least two callers; {renames} qualified",
            n.int("/settings/refactor_sample")
        ),
        format!("Run of {}, Yonk `{commit}`", &date[..10.min(date.len())]),
        // 1. Merge conflicts
        format!(
            "The newest {} two-parent merges of each repo",
            n.int("/settings/merges")
        ),
        format!(
            "| Of {} merges ({} conflicted) | Files |",
            n.repo_sum("merges"),
            n.repo_sum("conflicted_merges")
        ),
        format!(
            "| Conflicted files with markers | {files} | {} (low) |",
            millions(git_low)
        ),
        format!(
            "| Merged cleanly by Yonk | {removed} | {} to {} |",
            millions(n.o200k("/conflicts/removed/totals/low")),
            millions(n.o200k("/conflicts/removed/totals/high"))
        ),
        format!(
            "| of which changelogs | {} | {} |",
            count("changelog"),
            range(&["changelog"], millions)
        ),
        format!(
            "| of which config (mostly `package.json`) | {} | {} |",
            count("config"),
            range(&["config"], thousands)
        ),
        format!(
            "| of which source code | {} | {} |",
            count("code"),
            range(&["code"], thousands)
        ),
        format!(
            "| of which lockfiles and docs | {} | {} |",
            commas(n.at(&kind("lockfile", "n")) + n.at(&kind("docs", "n"))),
            range(&["lockfile", "docs"], thousands)
        ),
        format!(
            "| Still conflicted with Yonk | {} | {} with git, {} with Yonk (-{still_saved:.0}%) |",
            n.int("/conflicts/still_conflicted/files"),
            millions(still_git),
            millions(still_yonk)
        ),
        format!(
            "| **All conflicted files** | {files} | **{} with git, {} with Yonk (-{saved:.0}%)** |",
            millions(git_low),
            millions(yonk_low)
        ),
        format!(
            "(median {} tokens a file even when it reads only the hunks)",
            n.tok(&kind("changelog", "medians/low"))
        ),
        format!("Second come `package.json` files ({},", count("config")),
        format!(
            "Each is small: a median of {} tokens",
            n.tok(&kind("config", "medians/low"))
        ),
        format!(
            "a median of {} tokens (hunks only) to {} (whole file) for each of the {} code files",
            n.tok(&kind("code", "medians/low")),
            n.tok(&kind("code", "medians/high")),
            count("code")
        ),
        format!("resolving them costs {still_saved:.0}% fewer tokens"),
        format!("more files removed than the {removed} here"),
        // 2. Reading
        format!(
            "| {reads} functions (median file {} lines, function {} lines) | Median | Total |",
            n.int("/reads/median_file_lines"),
            n.int("/reads/median_fn_lines")
        ),
        format!(
            "| Read the whole file | {} | {} |",
            read("read_file"),
            millions(read_total("read_file"))
        ),
        format!(
            "| Read exactly the function's lines | {} | {} |",
            read("read_range"),
            thousands(read_total("read_range"))
        ),
        format!(
            "| `yonk show path::name` | {} | {} |",
            read("yonk_show"),
            thousands(read_total("yonk_show"))
        ),
        format!(
            "`yonk show` costs {:.1}% of reading whole files",
            read_total("yonk_show") / read_total("read_file") * 100.0
        ),
        format!(
            "it costs {:.2}x of that in total and {} tokens more at the median",
            n.o200k("/reads/yonk_show_vs_read_range"),
            commas(
                n.o200k("/reads/medians/yonk_show").round()
                    - n.o200k("/reads/medians/read_range").round()
            )
        ),
        format!(
            "on {} functions: median {} against {} tokens, {:.0}% of the total",
            n.int("/context/n"),
            n.tok("/context/medians/yonk_context"),
            n.tok("/context/medians/baseline"),
            n.o200k("/context/yonk_vs_baseline") * 100.0
        ),
        // 3. Editing
        format!("one new line inside each of the {edits} functions"),
        format!(
            "| Search-and-replace, whole function as `old_string` | {} | {} | {tabs} / {dedent} |",
            edit("sr_whole"),
            edit_total("sr_whole")
        ),
        format!(
            "| Search-and-replace, smallest unique snippet | {} | {} | |",
            edit("sr_small"),
            edit_total("sr_small")
        ),
        format!(
            "| `yonk edit replace path::name` with the new function | {} | {} | none (no old text) |",
            edit("yonk_edit"),
            edit_total("yonk_edit")
        ),
        format!(
            "smallest snippet unique in the function | {} | {} | **{patch_tabs} / {patch_dedent}** |",
            edit("yonk_patch"),
            edit_total("yonk_patch")
        ),
        format!(
            "a whole-function search-and-replace ({:.2}x) but {small_times} times a small targeted one",
            n.o200k("/edits/yonk_vs_sr_whole")
        ),
        format!(
            "totals {:.2}x of it ({:.2}x with Anthropic's tokenizer)",
            n.o200k("/edits/yonk_patch_vs_sr_small"),
            n.at("/edits/yonk_patch_vs_sr_small/1")
        ),
        format!(
            "In none of the {edits} did it land a wrong edit"
        ),
        format!("it fails for {tabs} of the {edits} functions"),
        format!("stripped it fails for {dedent} (most methods)"),
        format!(
            "a median of {} tokens (the error",
            edit("retry")
        ),
        format!(
            "lands the exact edit in all {} cases both ways",
            n.int("/edits/patch_window_found")
        ),
        // 4. Renaming
        format!("{renames} renames (median"),
        format!(
            "| `yonk refactor rename` | {rename} | {} | |",
            thousands(rename_total("yonk_refactor"))
        ),
        format!(
            "| grep, then one search-and-replace per changed line | {} | {} | {}x |",
            n.tok("/refactor/medians/sr_total"),
            thousands(rename_total("sr_total")),
            vs("yonk_vs_sr")
        ),
        format!(
            "(Claude Code's `Edit` requires it) | {} | {} | {}x |",
            n.tok("/refactor/medians/sr_total_with_reads"),
            millions(rename_total("sr_total_with_reads")),
            vs("yonk_vs_sr_with_reads")
        ),
        format!(
            "| grep, then one `replace_all` edit per file | {} | {} | {}x |",
            n.tok("/refactor/medians/replace_all_total"),
            thousands(rename_total("replace_all_total")),
            vs("yonk_vs_replace_all")
        ),
        format!(
            "Yonk is about {:.0}x cheaper than per-site edits, {:.1}x cheaper than `replace_all`, and over {over:.0}x cheaper",
            rename_median("sr_total") / rename_median("yonk_refactor"),
            rename_median("replace_all_total") / rename_median("yonk_refactor")
        ),
        format!(
            "in {} of the {renames} renames",
            n.int("/refactor/renames_where_grep_finds_more")
        ),
        // 5. Drift radar
        format!(
            "On the {} duplicate functions it warned about (the radar found {} duplicate groups",
            n.int("/dupes/warned"),
            n.int("/dupes/groups")
        ),
        format!(
            "adds a median of {} tokens to a write that cost {}",
            n.tok("/dupes/medians/warning"),
            n.tok("/dupes/medians/duplicate_written")
        ),
        // 6. Fixed costs
        format!(
            "| Claude Code skill description | {} |",
            fixed("skill_description")
        ),
        format!("| Claude Code skill body | {} |", fixed("skill_body")),
        format!(
            "| `AGENTS.md` snippet (Codex and others) | {} |",
            fixed("agents_md_snippet")
        ),
        format!(
            "| MCP tool definitions ({} tools) | {} |",
            n.int("/overhead/mcp_tools"),
            fixed("mcp_tool_definitions")
        ),
        format!(
            "At most about {} tokens a session ({};",
            commas((every_session / 100.0).round() * 100.0),
            commas(every_session)
        ),
        format!("(median {}) avoided by `yonk show`", read("read_file")),
    ]
}

/// The paragraph under the README's token table, as `results.json` has it.
fn readme_token_paragraph(results: &Value) -> String {
    let n = Numbers(results);
    let small = n.o200k("/edits/medians/sr_small").round();
    let replace = n.o200k("/edits/medians/yonk_edit").round();
    format!(
        "The honest part: most of the merge saving is changelogs, not code (the {} source files \
         Yonk merged cleanly would have cost an agent only {} tokens to resolve, reading just the \
         hunks). `yonk show` saves nothing against an agent that already reads just the right line \
         range. For a small edit inside a function, `yonk edit patch` only matches \
         search-and-replace, and `yonk edit replace` costs {:.1}x as much ({} tokens). The drift \
         radar buys less duplicated code, not cheaper sessions. Reproduce it with \
         `bench/tokens/run.sh`.",
        n.int("/conflicts/removed_by_kind/code/n"),
        thousands(n.o200k("/conflicts/removed_by_kind/code/totals/low")),
        replace / small,
        commas(replace)
    )
}

fn token_results() -> Value {
    serde_json::from_str(&repo_file("bench/tokens/results.json")).unwrap()
}

/// Bead yonk-ooz3g: a new token run must update the benchmark page too.
#[test]
fn tokens_doc_matches_results_json() {
    let doc = unwrapped(&repo_file("docs/bench/TOKENS.md"));
    let missing: Vec<String> = tokens_doc_quotes(&token_results())
        .into_iter()
        .filter(|quote| !doc.contains(quote.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "docs/bench/TOKENS.md drifted from bench/tokens/results.json; it should say:\n{}\n",
        missing.join("\n")
    );
}

/// Bead yonk-ooz3g: and the text under the README's table.
#[test]
fn readme_token_paragraph_matches_results_json() {
    let readme = repo_file("README.md");
    let (_, section) = readme
        .split_once("\n## Token savings")
        .expect("README has a \"Token savings\" section");
    // The first paragraph after the table.
    let paragraph = section
        .split("\n\n")
        .skip_while(|block| !block.starts_with('|'))
        .nth(1)
        .expect("a paragraph follows the token table");
    assert_eq!(
        unwrapped(paragraph),
        readme_token_paragraph(&token_results())
    );
}

/// The two checks above have teeth: changing a result changes what they want.
#[test]
fn the_token_text_checks_follow_their_results() {
    let results = token_results();
    let doc = tokens_doc_quotes(&results);
    let readme = readme_token_paragraph(&results);
    let changed = |pointer: &str| {
        let mut changed = results.clone();
        let n = changed.pointer_mut(pointer).expect(pointer);
        *n = Value::from(n.as_f64().unwrap() as u64 * 10 + 1000);
        changed
    };
    for pointer in [
        "/repos/0/conflicted_merges",
        "/settings/merges",
        "/conflicts/removed_by_kind/docs/totals/high/0",
        "/conflicts/removed_by_kind/changelog/medians/low/0",
        "/conflicts/still_conflicted/yonk_hunk_tokens/0",
        "/reads/median_fn_lines",
        "/context/medians/baseline/0",
        "/edits/patch_dedent_drift_fails",
        "/edits/medians/retry/0",
        "/refactor/renames_where_grep_finds_more",
        "/dupes/groups",
        "/overhead/mcp_tools",
        "/overhead/agents_md_snippet/0",
    ] {
        assert_ne!(tokens_doc_quotes(&changed(pointer)), doc, "{pointer}");
    }
    for pointer in [
        "/conflicts/removed_by_kind/code/n",
        "/conflicts/removed_by_kind/code/totals/low/0",
        "/edits/medians/sr_small/0",
        "/edits/medians/yonk_edit/0",
    ] {
        assert_ne!(readme_token_paragraph(&changed(pointer)), readme, "{pointer}");
    }
}
