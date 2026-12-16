//! The public benchmark harness (`bench/run.sh` + `bench/aggregate.py`), end
//! to end on two local fixture repos cloned over `file://` (no network):
//! `--repos 2` writes a valid results.json and a markdown table with git vs
//! Yonk conflicts, the clean-but-differs-from-human check, and time per repo;
//! a repo that did not run is reported as "not run", never as zero.
//!
//! `committed_results_cover_every_repo_in_repos_toml` (bead yonk-gxv4): the
//! committed `bench/results.json` is a run of every repo in
//! `bench/repos.toml`, at its pinned commit, with totals that add up, and
//! `bench/results.md` is the table written with it.

#[path = "../src/test_support.rs"]
mod test_support;

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    root: PathBuf,
    date: u64,
    /// This sandbox's snapshot of the yonk binary under test.
    yonk: YonkSnapshot,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-harness-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "src", "work"] {
            enospc::io_ok(
                std::fs::create_dir_all(root.join(d)),
                "creating the test sandbox",
            );
        }
        let yonk = YonkSnapshot::new(&root.join("bin"));
        Sandbox {
            root,
            date: 1_700_000_000,
            yonk,
        }
    }

    fn env(&self, c: &mut Command) {
        let home = self.root.join("home");
        c.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Yonk Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Yonk Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("TMPDIR", self.root.join("tmp"))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_BIN")
            .env_remove("YONK_STATS");
    }

    fn git_out(&mut self, repo: &Path, args: &[&str]) -> Output {
        self.date += 60;
        let mut c = Command::new("git");
        c.current_dir(repo).args(args);
        self.env(&mut c);
        let date = format!("@{} +0000", self.date);
        c.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        enospc::output_ok(c.output(), "running git")
    }

    fn git(&mut self, repo: &Path, args: &[&str]) -> String {
        let out = self.git_out(repo, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit_file(&mut self, repo: &Path, file: &str, text: &str) {
        enospc::io_ok(std::fs::write(repo.join(file), text), "writing a test file");
        self.git(repo, &["add", "-A"]);
        self.git(repo, &["commit", "-q", "-m", file]);
    }

    /// A repo whose history has one merge: both sides append a different
    /// function to `file` (git conflicts, Yonk merges it), resolved by hand
    /// as `resolution`. Returns (path, pinned HEAD).
    fn fixture_repo(
        &mut self,
        name: &str,
        file: &str,
        base: &str,
        ours: &str,
        theirs: &str,
        resolution: &str,
    ) -> (PathBuf, String) {
        let repo = self.root.join("src").join(name);
        enospc::io_ok(std::fs::create_dir_all(&repo), "creating the test sandbox");
        self.git(&repo, &["init", "-q", "-b", "main"]);
        self.commit_file(&repo, file, base);
        self.git(&repo, &["checkout", "-q", "-b", "side"]);
        self.commit_file(&repo, file, theirs);
        self.git(&repo, &["checkout", "-q", "main"]);
        self.commit_file(&repo, file, ours);
        let out = self.git_out(&repo, &["merge", "-q", "--no-ff", "--no-edit", "side"]);
        assert!(!out.status.success(), "expected a git conflict in {name}");
        self.commit_file(&repo, file, resolution);
        let head = self.git(&repo, &["rev-parse", "HEAD"]);
        (repo, head)
    }

    fn config(&self, repos: &[(&str, &Path, &str, &str)]) -> PathBuf {
        let mut toml = String::from("# fixture\n");
        for (name, path, commit, lang) in repos {
            toml.push_str(&format!(
                "\n[[repo]]\nname = \"{name}\"\nurl = \"file://{}\"\ncommit = \"{commit}\"\nlanguage = \"{lang}\"\nmax_merges = 50\n",
                path.display()
            ));
        }
        let p = self.root.join("repos.toml");
        enospc::io_ok(std::fs::write(&p, toml), "writing the repos config");
        p
    }

    fn bench_dir() -> PathBuf {
        test_support::manifest_dir().join("../../bench")
    }

    fn run_sh(&self, config: &Path, extra: &[&str]) -> Output {
        let mut c = Command::new("bash");
        c.arg(Self::bench_dir().join("run.sh"))
            .arg("--config")
            .arg(config)
            .arg("--work")
            .arg(self.root.join("work"))
            .arg("--out")
            .arg(self.root.join("results.json"))
            .arg("--markdown")
            .arg(self.root.join("results.md"))
            .arg("--yonk")
            .arg(self.yonk.path())
            .args(extra);
        self.env(&mut c);
        enospc::output_ok(c.output(), "running bench/run.sh")
    }

    /// Every `*.bench.log` and `*.clone.log` run.sh left in the work dir,
    /// checked for a full disk (bead yonk-6tbj): a repo whose clone or run
    /// failed still leaves run.sh exiting 0 (its row is an "error" in
    /// results.json), so the logs are the only place the environment
    /// shows, and a test must not read such a run as missing output.
    fn check_work_logs(&self, what: &str) {
        let work = self.root.join("work");
        let mut logs = Vec::new();
        for entry in enospc::io_ok(std::fs::read_dir(&work), "reading the bench work logs") {
            let path = enospc::io_ok(entry, "reading the bench work logs").path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".bench.log") && !name.ends_with(".clone.log") {
                continue;
            }
            let text = enospc::io_ok(std::fs::read_to_string(&path), "reading a bench work log");
            logs.push(format!("{name}: {text}"));
        }
        enospc::check_texts(&logs, what);
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const PY_BASE: &str = "def a():\n    return 1\n";
const GO_BASE: &str = "package m\n\nfunc A() int {\n\treturn 1\n}\n";

fn two_fixture_repos(sb: &mut Sandbox) -> [(PathBuf, String); 2] {
    let py = sb.fixture_repo(
        "py",
        "m.py",
        PY_BASE,
        &format!("{PY_BASE}\n\ndef b():\n    return 2\n"),
        &format!("{PY_BASE}\n\ndef c():\n    return 3\n"),
        // The human kept both functions, in the order Yonk would.
        &format!("{PY_BASE}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n"),
    );
    let go = sb.fixture_repo(
        "go",
        "m.go",
        GO_BASE,
        &format!("{GO_BASE}\nfunc B() int {{\n\treturn 2\n}}\n"),
        &format!("{GO_BASE}\nfunc C() int {{\n\treturn 3\n}}\n"),
        // The human dropped C: Yonk's clean result differs from it.
        &format!("{GO_BASE}\nfunc B() int {{\n\treturn 2\n}}\n"),
    );
    [py, go]
}

#[test]
fn run_sh_on_two_fixture_repos_writes_json_and_markdown() {
    let mut sb = Sandbox::new("two");
    let [(py, py_head), (go, go_head)] = two_fixture_repos(&mut sb);
    let config = sb.config(&[
        ("fixture/py", &py, &py_head, "python"),
        ("fixture/go", &go, &go_head, "go"),
        ("fixture/not-selected", &py, &py_head, "python"),
    ]);

    // No `--jobs`: `yonk bench` on main has no `--jobs` flag yet (yonk-5nv),
    // and run.sh only passes it through when given.
    let out = sb.run_sh(&config, &["--repos", "2"]);
    sb.check_work_logs("running the bench harness");
    assert!(
        out.status.success(),
        "run.sh failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .expect("results.json is valid JSON");
    assert_eq!(doc["version"], 1);
    let repos = doc["repos"].as_array().unwrap();
    assert_eq!(repos.len(), 2, "--repos 2 selects the first two");
    for (r, name, head) in [
        (&repos[0], "fixture/py", &py_head),
        (&repos[1], "fixture/go", &go_head),
    ] {
        assert_eq!(r["name"], name);
        assert_eq!(r["commit"], head.as_str());
        assert_eq!(r["status"], "ok", "{r}");
        assert!(r["seconds"].as_f64().unwrap() >= 0.0);
        assert_eq!(r["summary"]["merges"], 1);
        assert_eq!(r["summary"]["git_conflicts"], 1);
        assert_eq!(r["summary"]["yonk_conflicts"], 0);
        assert_eq!(r["summary"]["conflicts_removed"], 1);
        assert_eq!(r["code"]["conflicts_removed"], 1);
        assert_eq!(r["code"]["conflicts_added"], 0);
        // The real `yonk bench --json` summary's `caught_breaks`, copied
        // into the public-run fields (bead yonk-etyy).
        assert_eq!(r["caught_breaks"], r["summary"]["caught_breaks"], "{r}");
        assert_eq!(r["caught_breaks"], 0, "{r}");
        assert_eq!(r["repo"], name);
    }
    assert_eq!(repos[0]["summary"]["matches_human"], 1);
    assert_eq!(repos[1]["summary"]["differs_from_human"], 1);
    assert_eq!(
        repos[1]["differs_from_human_commits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let t = &doc["totals"];
    assert_eq!(t["repos_run"], 2);
    assert_eq!(t["git_conflicts"], 2);
    assert_eq!(t["conflicts_removed"], 2);
    assert_eq!(t["conflicts_removed_percent"], 100.0);
    assert_eq!(t["differs_from_human"], 1);
    // Bead yonk-aa0q: the real `yonk bench --json` `human` object (files),
    // copied per repo and summed.
    assert_eq!(repos[0]["human"]["matches_human"], 1, "{}", repos[0]);
    assert_eq!(repos[1]["human"]["differs_from_human"], 1, "{}", repos[1]);
    assert_eq!(t["human"]["repos"], 2);
    assert_eq!(t["human"]["files_compared"], 2);
    assert_eq!(t["human"]["matches_human"], 1);
    assert_eq!(t["human"]["matches_human_ws"], 0);
    assert_eq!(t["human"]["differs_from_human"], 1);

    let md = std::fs::read_to_string(sb.root.join("results.md")).unwrap();
    assert!(
        md.starts_with("Yonk would have removed 2 of 2 conflicted files (100%)"),
        "{md}"
    );
    assert!(
        md.contains(
            "\nHuman resolution: 1 of 2 conflicts Yonk removed match exactly, \
             0 more ignoring whitespace, 1 differ (false clean candidates): \
             0 order only, 0 human-only edits, 1 content.\n"
        ),
        "{md}"
    );
    assert_eq!(t["human"]["differences"]["content"], 1);
    assert_eq!(t["human"]["differences_repos"], 2);
    assert!(
        md.contains("| Git conflicts | Yonk conflicts | Removed |"),
        "{md}"
    );
    assert!(
        md.contains(
            "| Added (code) | Clean merges refused | Caught breaks | Clean, differs from human |"
        ),
        "{md}"
    );
    assert!(md.contains("| Time (s) |"), "{md}");
    let rows: Vec<&str> = md
        .lines()
        .filter(|l| l.starts_with("| [fixture/"))
        .collect();
    assert_eq!(rows.len(), 2, "{md}");
    assert!(
        rows[0].contains("| python | 1 | 1 | 0 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 0 of 1 | 0 |"),
        "{md}"
    );
    assert!(
        rows[1].contains("| go | 1 | 1 | 0 | 1 | 1 | 1 | 100% | 0 | 0 | 0 | 1 of 1 | 0 |"),
        "{md}"
    );
    assert!(md.contains("**Total (2 of 2 repos)**"), "{md}");

    // A rerun reuses the clones (offline) and gives the same numbers.
    let again = sb.run_sh(&config, &["--repos", "2"]);
    sb.check_work_logs("re-running the bench harness");
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    let doc2: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    assert_eq!(doc2["totals"]["conflicts_removed"], 2);
}

/// `--prune` (bead yonk-ifd.1) deletes each clone right after its run, so a
/// 20-repo run needs disk for one clone at a time, and the numbers are the
/// same as without it.
#[test]
fn prune_deletes_each_clone_after_its_run() {
    let mut sb = Sandbox::new("prune");
    let [(py, py_head), (go, go_head)] = two_fixture_repos(&mut sb);
    let config = sb.config(&[
        ("fixture/py", &py, &py_head, "python"),
        ("fixture/go", &go, &go_head, "go"),
    ]);
    let out = sb.run_sh(&config, &["--repos", "2", "--prune"]);
    sb.check_work_logs("running the bench harness");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for slug in ["fixture-py", "fixture-go"] {
        assert!(
            !sb.root.join("work/repos").join(slug).exists(),
            "{slug} clone was pruned"
        );
        assert!(sb
            .root
            .join("work")
            .join(format!("{slug}.bench.json"))
            .exists());
    }
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .expect("results.json is valid JSON");
    assert_eq!(doc["totals"]["repos_run"], 2);
    assert_eq!(doc["totals"]["git_conflicts"], 2);
    assert_eq!(doc["totals"]["conflicts_removed"], 2);
    let md = std::fs::read_to_string(sb.root.join("results.md")).unwrap();
    assert!(md.contains("**Total (2 of 2 repos)**"), "{md}");
}

#[test]
fn repos_that_did_not_run_or_failed_are_reported_as_such() {
    let mut sb = Sandbox::new("missing");
    let [(py, py_head), _] = two_fixture_repos(&mut sb);
    let gone = sb.root.join("src").join("does-not-exist");
    let config = sb.config(&[
        ("fixture/py", &py, &py_head, "python"),
        ("fixture/gone", &gone, &py_head, "go"),
    ]);
    let out = sb.run_sh(&config, &[]);
    sb.check_work_logs("running the bench harness");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    assert_eq!(doc["repos"][1]["status"], "error");
    assert!(doc["repos"][1]["error"]
        .as_str()
        .unwrap()
        .starts_with("clone failed"));
    assert_eq!(doc["totals"]["repos_run"], 1);

    // Aggregating a config entry with no output at all says "not run".
    let config3 = sb.config(&[
        ("fixture/py", &py, &py_head, "python"),
        ("fixture/gone", &gone, &py_head, "go"),
        ("fixture/later", &py, &py_head, "python"),
    ]);
    let agg = enospc::output_ok(
        Command::new("python3")
            .arg("-I")
            .arg(Sandbox::bench_dir().join("aggregate.py"))
            .arg("combine")
            .arg(&config3)
            .arg(sb.root.join("work"))
            .arg(sb.root.join("r3.json"))
            .arg(sb.root.join("r3.md"))
            .output(),
        "running aggregate.py",
    );
    assert!(
        agg.status.success(),
        "{}",
        String::from_utf8_lossy(&agg.stderr)
    );
    let md = std::fs::read_to_string(sb.root.join("r3.md")).unwrap();
    assert!(md.contains("| [fixture/later]("), "{md}");
    assert!(md.contains("| python | not run |"), "{md}");
    assert!(md.contains("**Total (1 of 3 repos)**"), "{md}");
}

#[test]
fn aggregate_counts_code_files_and_conflicts_yonk_added() {
    let sb = Sandbox::new("agg");
    let commit = "a".repeat(40);
    let config = sb.config(&[(
        "fixture/x",
        Path::new("/nonexistent"),
        &commit,
        "javascript",
    )]);
    let work = sb.root.join("work");
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-x.meta.json"),
            r#"{"status": "ok", "error": null, "seconds": 2.5, "yonk_version": "yonk 0.0.1", "jobs": 4}"#,
        ),
        "writing a fixture file",
    );
    // Git conflicted on a lockfile and two JS files; Yonk removed one JS
    // conflict and added one on a file git merged cleanly.
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-x.bench.json"),
            r#"{"version": 1,
            "summary": {"merges": 2, "skipped": 0, "git_conflicted_merges": 1,
                        "yonk_conflicted_merges": 2, "git_conflicts": 3, "yonk_conflicts": 3,
                        "conflicts_removed": 1, "conflicts_removed_percent": 33.3,
                        "matches_human": 0, "differs_from_human": 0},
            "merges": [
              {"commit": "1", "git_conflicted_files": ["a.js", "b.js", "package-lock.json"],
               "yonk_conflicted_files": ["b.js", "package-lock.json"], "conflicts_removed": 1,
               "yonk_matches_human": null},
              {"commit": "2", "git_conflicted_files": [], "yonk_conflicted_files": ["c.js"],
               "conflicts_removed": 0, "yonk_matches_human": null}]}"#,
        ),
        "writing a fixture file",
    );
    let out = enospc::output_ok(
        Command::new("python3")
            .arg("-I")
            .arg(Sandbox::bench_dir().join("aggregate.py"))
            .arg("combine")
            .arg(&config)
            .arg(&work)
            .arg(sb.root.join("r.json"))
            .arg(sb.root.join("r.md"))
            .output(),
        "running aggregate.py",
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("r.json")).unwrap()).unwrap();
    let t = &doc["totals"];
    assert_eq!(t["code_git_conflicts"], 2);
    assert_eq!(t["code_conflicts_removed"], 1);
    assert_eq!(t["code_conflicts_removed_percent"], 50.0);
    assert_eq!(t["code_conflicts_added"], 1);
    assert_eq!(t["conflicts_removed_percent"], 33.3);
    let md = std::fs::read_to_string(sb.root.join("r.md")).unwrap();
    assert!(
        md.starts_with(
            "Yonk would have removed 1 of 3 conflicted files (33.3%) over 2 merges in 1 repos; \
             1 of 2 (50%) in TS/JS, Python and Go files."
        ),
        "{md}"
    );
    assert!(
        md.contains("| javascript | 2 | 3 | 3 | 1 | 2 | 1 | 50% | 1 | 0 | 0 | 0 of 0 | 0 | 2 |"),
        "{md}"
    );
}

/// Bead yonk-etyy: `aggregate.py combine` copies each repo's
/// `summary.caught_breaks` into `repos[].caught_breaks` (0 for a yonk that
/// predates the field, `null` for a repo that did not run), sums it into
/// `totals.caught_breaks`, shows it in results.md, keeps caught-break files
/// out of "Added (code)", and writes the flat public-run fields so
/// `yonk bench --markdown` fills its "Caught breaks" column from the output.
#[test]
fn aggregate_copies_caught_breaks_into_repos_and_totals() {
    let sb = Sandbox::new("caught");
    let commit = "b".repeat(40);
    let config = sb.config(&[
        (
            "fixture/new",
            Path::new("/nonexistent"),
            &commit,
            "javascript",
        ),
        ("fixture/old", Path::new("/nonexistent"), &commit, "python"),
        ("fixture/later", Path::new("/nonexistent"), &commit, "go"),
    ]);
    let work = sb.root.join("work");
    for slug in ["fixture-new", "fixture-old"] {
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.meta.json")),
                r#"{"status": "ok", "error": null, "seconds": 1.0, "yonk_version": "yonk 0.0.1", "jobs": null}"#,
            ),
            "writing a fixture file",
        );
    }
    // Yonk conflicted on two files git merged cleanly: one is a caught
    // break (git's result has a broken reference), one a real added conflict.
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-new.bench.json"),
            r#"{"version": 1,
            "summary": {"merges": 3, "skipped": 0, "git_conflicted_merges": 1,
                        "yonk_conflicted_merges": 2, "git_conflicts": 1, "yonk_conflicts": 2,
                        "conflicts_removed": 1, "conflicts_added": 1, "caught_breaks": 1,
                        "clean_merges_refused": 1,
                        "matches_human": 0, "differs_from_human": 0},
            "merges": [
              {"commit": "1", "git_conflicted_files": ["a.js"], "yonk_conflicted_files": [],
               "conflicts_removed": 1, "yonk_matches_human": null},
              {"commit": "2", "git_conflicted_files": [],
               "yonk_conflicted_files": ["broken.js", "added.js"],
               "caught_breaks": 1, "caught_break_files": ["broken.js"],
               "clean_merges_refused": 1, "refused_clean_files": ["added.js"],
               "conflicts_removed": 0, "yonk_matches_human": null}]}"#,
        ),
        "writing a fixture file",
    );
    // A run by a yonk from before `caught_breaks` existed.
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-old.bench.json"),
            r#"{"version": 1,
            "summary": {"merges": 1, "skipped": 0, "git_conflicted_merges": 0,
                        "yonk_conflicted_merges": 0, "git_conflicts": 0, "yonk_conflicts": 0,
                        "conflicts_removed": 0, "matches_human": 0, "differs_from_human": 0},
            "merges": []}"#,
        ),
        "writing a fixture file",
    );
    let out = enospc::output_ok(
        Command::new("python3")
            .arg("-I")
            .arg(Sandbox::bench_dir().join("aggregate.py"))
            .arg("combine")
            .arg(&config)
            .arg(&work)
            .arg(sb.root.join("r.json"))
            .arg(sb.root.join("r.md"))
            .output(),
        "running aggregate.py",
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("r.json")).unwrap()).unwrap();
    let repos = doc["repos"].as_array().unwrap();
    assert_eq!(repos[0]["caught_breaks"], 1);
    assert_eq!(repos[0]["repo"], "fixture/new");
    assert_eq!(repos[0]["head"], "bbbbbbbbbb");
    assert_eq!(repos[0]["merges"], 3);
    assert_eq!(repos[0]["git_conflicts"], 1);
    assert_eq!(repos[0]["removed"], 1);
    assert_eq!(repos[0]["added"], 1);
    assert_eq!(repos[0]["code"]["conflicts_added"], 1);
    assert_eq!(repos[0]["code"]["caught_breaks"], 1);
    // Bead yonk-5d5d: the added conflict was a clean merge refused.
    assert_eq!(repos[0]["clean_merges_refused"], 1);
    assert_eq!(repos[0]["code"]["clean_merges_refused"], 1);
    assert_eq!(repos[1]["clean_merges_refused"], 0, "older yonk: 0");
    assert!(repos[2]["clean_merges_refused"].is_null(), "not run");
    assert_eq!(repos[1]["caught_breaks"], 0, "older yonk: 0, not missing");
    assert_eq!(repos[1]["added"], 0);
    assert_eq!(repos[2]["status"], "not_run");
    assert!(repos[2]["caught_breaks"].is_null(), "not run is never 0");
    let t = &doc["totals"];
    assert_eq!(t["caught_breaks"], 1);
    assert_eq!(t["code_caught_breaks"], 1);
    assert_eq!(t["code_conflicts_added"], 1);
    assert_eq!(t["clean_merges_refused"], 1);
    assert_eq!(t["code_clean_merges_refused"], 1);
    let md = std::fs::read_to_string(sb.root.join("r.md")).unwrap();
    assert!(
        md.contains(
            "| Added (code) | Clean merges refused | Caught breaks | Clean, differs from human |"
        ),
        "{md}"
    );
    assert!(
        md.contains("| javascript | 3 | 1 | 2 | 1 | 1 | 1 | 100% | 1 | 1 | 1 | 0 of 0 | 0 | 1 |"),
        "{md}"
    );
    assert!(
        md.contains("| python | 1 | 0 | 0 | 0 | 0 | 0 | n/a | 0 | 0 | 0 | 0 of 0 | 0 | 1 |"),
        "{md}"
    );
    assert!(
        md.contains("| go | not run | | | | | | | | | | | |  |"),
        "{md}"
    );
    assert!(
        md.contains("| **Total (2 of 3 repos)** | | 4 | 1 | 2 | 1 | 1 | 1 | 100% | 1 | 1 | 1 | 0 of 0 | 0 | 2 |"),
        "{md}"
    );

    // The public table renders the column from this output: only the repos
    // that ran, with their caught breaks.
    let ran: Vec<_> = repos
        .iter()
        .filter(|r| r["status"] == "ok")
        .cloned()
        .collect();
    let public = sb.root.join("public.json");
    enospc::io_ok(
        std::fs::write(
            &public,
            serde_json::to_string(&serde_json::json!({ "repos": ran })).unwrap(),
        ),
        "writing a fixture file",
    );
    let table = enospc::output_ok(
        sb.yonk
            .command()
            .args(["bench", "--markdown"])
            .arg(&public)
            .output(),
        "running yonk bench --markdown",
    );
    assert!(
        table.status.success(),
        "{}",
        String::from_utf8_lossy(&table.stderr)
    );
    let table = String::from_utf8_lossy(&table.stdout);
    assert!(
        table.contains("| fixture/new (`bbbbbbbbbb`) | 3 | 1 | 1 | 1 | 1 | 1 | 0 |"),
        "{table}"
    );
    assert!(
        table.contains("| fixture/old (`bbbbbbbbbb`) | 1 | 0 | 0 | 0 | 0 | 0 | 0 |"),
        "{table}"
    );
}

/// `name` and `commit` of each `[[repo]]` in a repos.toml (the keys the
/// committed file uses; full TOML parsing is aggregate.py's job).
fn toml_repos(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let value = |line: &str| {
        line.split_once('=')
            .map(|(_, v)| v.trim().trim_matches('"').to_owned())
    };
    for line in text.lines().map(str::trim) {
        if line == "[[repo]]" {
            out.push((String::new(), String::new()));
        } else if let Some(last) = out.last_mut() {
            if line.starts_with("name ") || line.starts_with("name=") {
                last.0 = value(line).unwrap();
            } else if line.starts_with("commit ") || line.starts_with("commit=") {
                last.1 = value(line).unwrap();
            }
        }
    }
    out
}

#[test]
fn committed_results_cover_every_repo_in_repos_toml() {
    let root = test_support::manifest_dir().join("../..");
    let repos = toml_repos(&std::fs::read_to_string(root.join("bench/repos.toml")).unwrap());
    assert_eq!(
        repos.len(),
        20,
        "bench/repos.toml lists the 20 public repos"
    );
    let doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root.join("bench/results.json")).expect("bench/results.json"),
    )
    .expect("bench/results.json is valid JSON");
    assert_eq!(doc["version"], 1);
    let ran = doc["repos"].as_array().expect("repos");
    assert_eq!(ran.len(), repos.len());
    let sum = |key: &str| -> u64 {
        ran.iter()
            .map(|r| r["summary"][key].as_u64().expect(key))
            .sum()
    };
    for ((name, commit), r) in repos.iter().zip(ran) {
        assert_eq!(r["name"], name.as_str());
        assert_eq!(
            r["commit"],
            commit.as_str(),
            "{name} ran at its pinned commit"
        );
        assert_eq!(r["status"], "ok", "{name} ran: {r}");
        let s = &r["summary"];
        let (git, yonk, removed) = (
            s["git_conflicts"].as_u64().unwrap(),
            s["yonk_conflicts"].as_u64().unwrap(),
            s["conflicts_removed"].as_u64().unwrap(),
        );
        assert!(removed <= git && yonk + removed >= git, "{name}: {s}");
    }
    let t = &doc["totals"];
    assert_eq!(t["repos_run"], 20);
    assert_eq!(t["repos_selected"], 20);
    for key in [
        "merges",
        "git_conflicts",
        "yonk_conflicts",
        "conflicts_removed",
        "skipped",
    ] {
        assert_eq!(t[key].as_u64(), Some(sum(key)), "totals.{key}");
    }
    let md = std::fs::read_to_string(root.join("bench/results.md")).expect("bench/results.md");
    let headline = format!(
        "Yonk would have removed {} of {} conflicted files",
        t["conflicts_removed"], t["git_conflicts"]
    );
    assert!(
        md.starts_with(&headline),
        "bench/results.md is not this run's table:\n{md}"
    );
    assert!(
        md.contains(&format!(
            "| **Total (20 of 20 repos)** | | {} |",
            t["merges"]
        )),
        "{md}"
    );
}

/// Bead yonk-aa0q: `aggregate.py combine` copies each repo's top-level
/// `human` object (`yonk bench --json`, counts in files) into `repos[].human`
/// (`null` for a yonk that predates it or a repo that did not run), sums the
/// counts into `totals.human`, and adds a "Human resolution" line to the
/// markdown, saying how many repos report it when not all do.
#[test]
fn aggregate_sums_human_counts_across_repos() {
    let sb = Sandbox::new("human");
    let commit = "c".repeat(40);
    let none = Path::new("/nonexistent");
    let config = sb.config(&[
        ("fixture/one", none, &commit, "javascript"),
        ("fixture/two", none, &commit, "python"),
        ("fixture/old", none, &commit, "go"),
        ("fixture/later", none, &commit, "go"),
    ]);
    let work = sb.root.join("work");
    let summary = r#""summary": {"merges": 1, "skipped": 0, "git_conflicted_merges": 1,
        "yonk_conflicted_merges": 0, "git_conflicts": 1, "yonk_conflicts": 0,
        "conflicts_removed": 1, "matches_human": 0, "differs_from_human": 0}"#;
    let human = |exact: u32, ws: u32, differs: u32, cands: &str| {
        format!(
            r#", "human": {{"files_compared": {}, "matches_human": {exact},
                "matches_human_ws": {ws}, "differs_from_human": {differs},
                "false_clean_candidates": [{cands}]}}"#,
            exact + ws + differs
        )
    };
    let benches = [
        (
            "fixture-one",
            human(3, 1, 2, r#"{"commit": "c1", "path": "a.js"}"#),
        ),
        (
            "fixture-two",
            human(4, 0, 1, r#"{"commit": "c2", "path": "b.py"}"#),
        ),
        // A run by a yonk from before the `human` object existed.
        ("fixture-old", String::new()),
    ];
    for (slug, h) in &benches {
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.meta.json")),
                r#"{"status": "ok", "error": null, "seconds": 1.0, "yonk_version": "yonk 0.0.1", "jobs": null}"#,
            ),
            "writing a fixture file",
        );
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.bench.json")),
                format!(r#"{{"version": 1, {summary}, "merges": []{h}}}"#),
            ),
            "writing a fixture file",
        );
    }
    let combine = |out: &str| {
        let o = enospc::output_ok(
            Command::new("python3")
                .arg("-I")
                .arg(Sandbox::bench_dir().join("aggregate.py"))
                .arg("combine")
                .arg(&config)
                .arg(&work)
                .arg(sb.root.join(format!("{out}.json")))
                .arg(sb.root.join(format!("{out}.md")))
                .output(),
            "running aggregate.py",
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let doc: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(sb.root.join(format!("{out}.json"))).unwrap(),
        )
        .unwrap();
        let md = std::fs::read_to_string(sb.root.join(format!("{out}.md"))).unwrap();
        (doc, md)
    };

    let (doc, md) = combine("r");
    let repos = doc["repos"].as_array().unwrap();
    assert_eq!(repos[0]["human"]["files_compared"], 6);
    assert_eq!(repos[0]["human"]["matches_human_ws"], 1);
    assert_eq!(
        repos[0]["human"]["false_clean_candidates"][0]["path"],
        "a.js"
    );
    assert_eq!(repos[1]["human"]["differs_from_human"], 1);
    assert!(repos[2]["human"].is_null(), "older yonk: null, not zeros");
    assert_eq!(repos[3]["status"], "not_run");
    assert!(repos[3]["human"].is_null());
    let h = &doc["totals"]["human"];
    assert_eq!(h["repos"], 2);
    assert_eq!(h["files_compared"], 11);
    assert_eq!(h["matches_human"], 7);
    assert_eq!(h["matches_human_ws"], 1);
    assert_eq!(h["differs_from_human"], 3);
    assert!(
        md.ends_with(
            "|\n\nHuman resolution: 7 of 11 conflicts Yonk removed match exactly, \
             1 more ignoring whitespace, 3 differ (false clean candidates); \
             2 of 3 repos report it.\n"
        ),
        "{md}"
    );

    // No repo reports it (every run by an older yonk): no line, zero totals.
    for slug in ["fixture-one", "fixture-two"] {
        std::fs::remove_file(work.join(format!("{slug}.meta.json"))).unwrap();
    }
    let (doc, md) = combine("old");
    assert_eq!(doc["totals"]["human"]["repos"], 0);
    assert_eq!(doc["totals"]["human"]["files_compared"], 0);
    assert!(!md.contains("Human resolution"), "{md}");
}

/// Bead yonk-slg.65: `aggregate.py` copies each repo's `human.differences`
/// (files per class) into `repos[].human` (`null` for a yonk that predates
/// it), sums them into `totals.human.differences`, and breaks the "Human
/// resolution" line down by class only when every repo with a `human`
/// object reports them.
#[test]
fn aggregate_sums_difference_classes() {
    let sb = Sandbox::new("classes");
    let commit = "c".repeat(40);
    let none = Path::new("/nonexistent");
    let config = sb.config(&[
        ("fixture/one", none, &commit, "javascript"),
        ("fixture/two", none, &commit, "python"),
        ("fixture/old", none, &commit, "go"),
    ]);
    let work = sb.root.join("work");
    let summary = r#""summary": {"merges": 1, "skipped": 0, "git_conflicted_merges": 1,
        "yonk_conflicted_merges": 0, "git_conflicts": 1, "yonk_conflicts": 0,
        "conflicts_removed": 1, "matches_human": 0, "differs_from_human": 0}"#;
    // exact, ws, then order_only, human_only_edit, content (None: a yonk
    // from before `differences`).
    let human = |exact: u32, ws: u32, classes: Option<[u32; 3]>| {
        let differs = classes.map_or(1, |c| c.iter().sum());
        let d = classes.map_or(String::new(), |[o, h, c]| {
            format!(
                r#""differences": {{"whitespace_only": {ws}, "order_only": {o},
                    "human_only_edit": {h}, "content": {c}}},"#
            )
        });
        format!(
            r#", "human": {{"files_compared": {}, "matches_human": {exact},
                "matches_human_ws": {ws}, "differs_from_human": {differs}, {d}
                "false_clean_candidates": [{{"commit": "c1", "path": "a.js", "class": "content"}}]}}"#,
            exact + ws + differs
        )
    };
    let write = |slug: &str, h: &str| {
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.meta.json")),
                r#"{"status": "ok", "error": null, "seconds": 1.0, "yonk_version": "yonk 0.0.1", "jobs": null}"#,
            ),
            "writing a fixture file",
        );
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.bench.json")),
                format!(r#"{{"version": 1, {summary}, "merges": []{h}}}"#),
            ),
            "writing a fixture file",
        );
    };
    let combine = |out: &str| {
        let o = enospc::output_ok(
            Command::new("python3")
                .arg("-I")
                .arg(Sandbox::bench_dir().join("aggregate.py"))
                .arg("combine")
                .arg(&config)
                .arg(&work)
                .arg(sb.root.join(format!("{out}.json")))
                .arg(sb.root.join(format!("{out}.md")))
                .output(),
            "running aggregate.py",
        );
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let doc: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(sb.root.join(format!("{out}.json"))).unwrap(),
        )
        .unwrap();
        let md = std::fs::read_to_string(sb.root.join(format!("{out}.md"))).unwrap();
        (doc, md)
    };

    write("fixture-one", &human(3, 1, Some([1, 2, 1])));
    write("fixture-two", &human(4, 0, Some([0, 0, 2])));
    let (doc, md) = combine("all");
    let repos = doc["repos"].as_array().unwrap();
    assert_eq!(repos[0]["human"]["differences"]["human_only_edit"], 2);
    assert_eq!(repos[0]["human"]["differences"]["whitespace_only"], 1);
    assert_eq!(repos[1]["human"]["differences"]["content"], 2);
    let h = &doc["totals"]["human"];
    assert_eq!(h["differences_repos"], 2);
    assert_eq!(h["differences"]["whitespace_only"], 1);
    assert_eq!(h["differences"]["order_only"], 1);
    assert_eq!(h["differences"]["human_only_edit"], 2);
    assert_eq!(h["differences"]["content"], 3);
    assert_eq!(h["differs_from_human"], 6);
    assert!(
        md.contains(
            "Human resolution: 7 of 14 conflicts Yonk removed match exactly, \
             1 more ignoring whitespace, 6 differ (false clean candidates): \
             1 order only, 2 human-only edits, 3 content.\n"
        ),
        "{md}"
    );

    // A repo run by a yonk from before `differences`: null there, and the
    // line no longer breaks the differences down (the classes would not
    // add up to `differ`).
    write("fixture-old", &human(1, 0, None));
    let (doc, md) = combine("mixed");
    assert!(doc["repos"][2]["human"]["differences"].is_null());
    assert_eq!(doc["totals"]["human"]["differences_repos"], 2);
    assert_eq!(doc["totals"]["human"]["differences"]["content"], 3);
    assert!(md.contains("7 differ (false clean candidates).\n"), "{md}");
}

/// Bead yonk-slg.62: `run.sh --why` passes `--why` to `yonk bench`, and
/// every repo that ran then carries a `why` block (`null` without the flag).
#[test]
fn run_sh_why_adds_a_why_block_per_repo() {
    let mut sb = Sandbox::new("why-run");
    let [(py, py_head), (go, go_head)] = two_fixture_repos(&mut sb);
    let config = sb.config(&[
        ("fixture/py", &py, &py_head, "python"),
        ("fixture/go", &go, &go_head, "go"),
    ]);
    let out = sb.run_sh(&config, &["--repos", "2", "--why"]);
    sb.check_work_logs("running the bench harness");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    for r in doc["repos"].as_array().unwrap() {
        // Yonk resolves both fixture conflicts: nothing left to explain.
        assert_eq!(r["why"]["files"], 0, "{r}");
        assert_eq!(r["why"]["code"]["files"], 0, "{r}");
        assert_eq!(r["why"]["counts"]["same_entity_both_sides"], 0, "{r}");
    }
    let w = &doc["totals"]["why"];
    assert_eq!(w["repos"], 2);
    assert_eq!(w["code"]["files"], 0);
    let md = std::fs::read_to_string(sb.root.join("results.md")).unwrap();
    assert!(
        md.contains("Why code files stay conflicted (`--why`): 0 files, 0 real"),
        "{md}"
    );

    // Without `--why`: no block, no line.
    let out = sb.run_sh(&config, &["--repos", "2"]);
    sb.check_work_logs("running the bench harness");
    assert!(out.status.success());
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    assert!(doc["repos"][0]["why"].is_null());
    assert_eq!(doc["totals"]["why"]["repos"], 0);
    let md = std::fs::read_to_string(sb.root.join("results.md")).unwrap();
    assert!(!md.contains("Why code files"), "{md}");
}

/// Bead yonk-slg.62: `aggregate.py` copies each repo's `--why` counts,
/// counts the code files (TS/JS, Python, Go) per reason from the merges'
/// `why` entries with up to 3 examples, and sums both into `totals.why`,
/// splitting the code files into real conflicts (`delete_vs_edit`,
/// `delete_vs_change`) and fixable ones (`caught_break` is neither).
#[test]
fn aggregate_sums_why_buckets_for_code_files() {
    let sb = Sandbox::new("why-agg");
    let commit = "c".repeat(40);
    let none = Path::new("/nonexistent");
    let config = sb.config(&[
        ("fixture/one", none, &commit, "javascript"),
        ("fixture/two", none, &commit, "python"),
        ("fixture/old", none, &commit, "go"),
    ]);
    let work = sb.root.join("work");
    let summary = r#""summary": {"merges": 1, "skipped": 0, "git_conflicted_merges": 1,
        "yonk_conflicted_merges": 1, "git_conflicts": 1, "yonk_conflicts": 1,
        "conflicts_removed": 0, "matches_human": 0, "differs_from_human": 0}"#;
    let write = |slug: &str, rest: &str| {
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.meta.json")),
                r#"{"status": "ok", "error": null, "seconds": 1.0, "yonk_version": "yonk 0.0.1", "jobs": null}"#,
            ),
            "writing a fixture file",
        );
        enospc::io_ok(
            std::fs::write(
                work.join(format!("{slug}.bench.json")),
                format!(r#"{{"version": 1, {summary}, {rest}}}"#),
            ),
            "writing a fixture file",
        );
    };
    let f = |path: &str, reason: &str| {
        format!(r#"{{"path": "{path}", "reason": "{reason}", "detail": null}}"#)
    };
    // Repo one: 4 same-entity code files (only 3 kept as examples), a
    // delete_vs_edit, and a package.json structured clash (not code).
    let one: Vec<String> = ["a.js", "b.ts", "c.mjs", "d.jsx"]
        .iter()
        .map(|p| f(p, "same_entity_both_sides"))
        .chain([
            f("e.js", "delete_vs_edit"),
            r#"{"path": "package.json", "reason": "structured_clash", "detail": "package_json:version"}"#.into(),
        ])
        .collect();
    write(
        "fixture-one",
        &format!(
            r#""why": {{"files": 6, "counts": {{"same_entity_both_sides": 4,
                "delete_vs_edit": 1, "structured_clash": 1}}}},
            "merges": [{{"commit": "m1", "why": [{}]}}]"#,
            one.join(",")
        ),
    );
    // Repo two: one same-entity, one delete_vs_change, one caught break,
    // one kept for a cross-file link (wanted too, bead yonk-n6aw).
    write(
        "fixture-two",
        &format!(
            r#""why": {{"files": 4, "counts": {{"same_entity_both_sides": 1,
                "delete_vs_change": 1, "caught_break": 1, "crossfile_kept": 1}}}},
            "merges": [{{"commit": "m2", "why": [{}, {}, {}, {}]}}]"#,
            f("x.py", "same_entity_both_sides"),
            f("y.py", "delete_vs_change"),
            f("z.go", "caught_break"),
            f("w_test.go", "crossfile_kept"),
        ),
    );
    // Repo old: run without `--why`.
    write("fixture-old", r#""merges": [{"commit": "m3"}]"#);

    let o = enospc::output_ok(
        Command::new("python3")
            .arg("-I")
            .arg(Sandbox::bench_dir().join("aggregate.py"))
            .arg("combine")
            .arg(&config)
            .arg(&work)
            .arg(sb.root.join("r.json"))
            .arg(sb.root.join("r.md"))
            .output(),
        "running aggregate.py",
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("r.json")).unwrap()).unwrap();
    let repos = doc["repos"].as_array().unwrap();
    let one = &repos[0]["why"];
    assert_eq!(one["files"], 6);
    assert_eq!(one["counts"]["structured_clash"], 1);
    assert_eq!(one["counts"]["parse_error"], 0);
    assert_eq!(one["code"]["files"], 5);
    assert_eq!(one["code"]["counts"]["same_entity_both_sides"], 4);
    assert_eq!(one["code"]["counts"]["structured_clash"], 0);
    let ex = one["code"]["examples"]["same_entity_both_sides"]
        .as_array()
        .unwrap();
    assert_eq!(ex.len(), 3);
    assert_eq!(ex[0]["commit"], "m1");
    assert_eq!(ex[0]["path"], "a.js");
    assert!(repos[2]["why"].is_null());

    let w = &doc["totals"]["why"];
    assert_eq!(w["repos"], 2);
    assert_eq!(w["files"], 10);
    assert_eq!(w["counts"]["same_entity_both_sides"], 5);
    assert_eq!(w["code"]["files"], 9);
    assert_eq!(w["code"]["counts"]["crossfile_kept"], 1);
    assert_eq!(w["code"]["counts"]["same_entity_both_sides"], 5);
    assert_eq!(w["code"]["real"], 2);
    assert_eq!(w["code"]["fixable"], 5);
    // Examples round-robin over the repos: one's first, then two's.
    let ex = w["code"]["examples"]["same_entity_both_sides"]
        .as_array()
        .unwrap();
    assert_eq!(ex.len(), 3);
    assert_eq!(
        (
            ex[0]["repo"].as_str(),
            ex[1]["repo"].as_str(),
            ex[1]["path"].as_str()
        ),
        (Some("fixture/one"), Some("fixture/two"), Some("x.py"))
    );
    let md = std::fs::read_to_string(sb.root.join("r.md")).unwrap();
    assert!(
        md.contains(
            "Why code files stay conflicted (`--why`): 9 files, 2 real (a side deleted \
             what the other changed), 5 fixable: same_entity_both_sides 5, \
             caught_break 1, crossfile_kept 1, delete_vs_change 1, delete_vs_edit 1; \
             2 of 3 repos ran with `--why`.\n"
        ),
        "{md}"
    );
}

/// Bead yonk-m0fk: run.sh takes the agent-PR corpus format (`[[merge]]`
/// entries) as its config. Per repo it fetches what the clone lacks (a
/// squash merge's PR side from refs/pull/<pr>/head) and replays exactly the
/// listed merges with `yonk bench --merges`; a side that can't be fetched
/// is a skipped merge, not a failed run.
#[test]
fn run_sh_replays_a_corpus_of_listed_merges() {
    let mut sb = Sandbox::new("corpus");
    let both = |extra: &str| {
        format!("{PY_BASE}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n{extra}")
    };
    // A real merge: both sides append a different function.
    let (repo, merge) = sb.fixture_repo(
        "agent",
        "m.py",
        PY_BASE,
        &format!("{PY_BASE}\n\ndef b():\n    return 2\n"),
        &format!("{PY_BASE}\n\ndef c():\n    return 3\n"),
        &both(""),
    );
    let merge_parents = sb.git(&repo, &["rev-list", "--parents", "-n", "1", &merge]);
    let mp: Vec<String> = merge_parents
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    // A squash merge of PR 7, whose head is only under refs/pull/7/head.
    sb.git(&repo, &["checkout", "-q", "-b", "pr"]);
    sb.commit_file(&repo, "m.py", &both("\n\ndef e():\n    return 5\n"));
    let pr_head = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.git(&repo, &["checkout", "-q", "main"]);
    sb.commit_file(&repo, "m.py", &both("\n\ndef d():\n    return 4\n"));
    let target = sb.git(&repo, &["rev-parse", "HEAD"]);
    let _ = sb.git_out(&repo, &["merge", "-q", "--squash", "pr"]);
    sb.commit_file(
        &repo,
        "m.py",
        &both("\n\ndef d():\n    return 4\n\n\ndef e():\n    return 5\n"),
    );
    let squash = sb.git(&repo, &["rev-parse", "HEAD"]);
    sb.git(&repo, &["update-ref", "refs/pull/7/head", &pr_head]);
    sb.git(&repo, &["branch", "-q", "-D", "pr", "side"]);
    let gone = "0123456789abcdef0123456789abcdef01234567";

    let url = format!("file://{}", repo.display());
    let entry = |kind: &str, pr: u32, m: &str, o: &str, t: &str| {
        format!(
            "\n[[merge]]\nrepo = \"fixture/agent\"\nurl = \"{url}\"\nlang = \"python\"\nagent = \"claude-code\"\n\
             kind = \"{kind}\"\npr = {pr}\nmerge = \"{m}\"\nparents = [\"{o}\", \"{t}\"]\nbase = \"{o}\"\n"
        )
    };
    let corpus = sb.root.join("corpus.toml");
    enospc::io_ok(
        std::fs::write(
            &corpus,
            format!(
                "# fixture corpus{}{}{}",
                entry("squash", 7, &squash, &target, &pr_head),
                entry("merge", 6, &merge, &mp[1], &mp[2]),
                // A PR whose head is gone: no refs/pull/8/head to fetch.
                entry("squash", 8, &target, &merge, gone),
            ),
        ),
        "writing a fixture file",
    );
    let out = sb.run_sh(&corpus, &[]);
    sb.check_work_logs("running the bench harness");
    assert!(
        out.status.success(),
        "run.sh failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    let repos = doc["repos"].as_array().unwrap();
    assert_eq!(repos.len(), 1, "{doc}");
    let r = &repos[0];
    assert_eq!(r["name"], "fixture/agent");
    assert_eq!(r["status"], "ok", "{r}");
    assert_eq!(r["summary"]["merges"], 2, "{r}");
    assert_eq!(r["summary"]["skipped"], 1, "{r}");
    assert_eq!(r["summary"]["git_conflicts"], 2, "{r}");
    assert_eq!(r["summary"]["conflicts_removed"], 2, "{r}");
    assert_eq!(r["summary"]["matches_human"], 2, "{r}");
    let list = std::fs::read_to_string(sb.root.join("work/fixture-agent.merges.txt")).unwrap();
    assert_eq!(
        list.lines().next().unwrap(),
        format!("{squash} {target} {pr_head}")
    );

    // A rerun is offline: everything it needs was fetched.
    std::fs::remove_dir_all(&repo).unwrap();
    let again = sb.run_sh(&corpus, &[]);
    sb.check_work_logs("re-running the bench harness");
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sb.root.join("results.json")).unwrap())
            .unwrap();
    assert_eq!(doc["repos"][0]["summary"]["conflicts_removed"], 2, "{doc}");
}

/// Bead yonk-6tbj: the work dir's redirected `*.bench.log` / `*.clone.log`
/// diagnostics are read before a test believes the run. A repo whose run
/// failed still leaves run.sh exiting 0 (its row is an "error" in
/// results.json), so a full disk shows only there; and a repo that failed
/// to clone for the intended, ordinary reason stays that failure.
#[test]
fn work_logs_are_checked_before_the_results() {
    let sb = Sandbox::new("logs");
    let work = sb.root.join("work");
    // An ordinary clone failure: the intended "error" row, no environment
    // error in sight.
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-gone.clone.log"),
            "fatal: repository 'file:///does-not-exist' does not exist\n",
        ),
        "writing a fixture file",
    );
    sb.check_work_logs("running the bench harness");

    // A full disk in a repo's own log: run.sh exited 0, so the log is the
    // only place the environment shows, and the check says it.
    enospc::io_ok(
        std::fs::write(
            work.join("fixture-py.bench.log"),
            "error: unable to write file 'm.py': No space left on device\n",
        ),
        "writing a fixture file",
    );
    let m = std::panic::catch_unwind(|| sb.check_work_logs("running the bench harness"))
        .expect_err("must panic")
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(m.starts_with(enospc::PREFIX), "{m}");
    assert!(m.contains("fixture-py.bench.log"), "{m}");
    assert!(m.contains("No space left on device"), "{m}");
}
