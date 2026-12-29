//! `yonk bench` counts a cross-file conflict link the merge driver makes
//! (bead yonk-slg.60's rule) as caught, not as a removed conflict (bead
//! yonk-slg.61), end to end on synthetic temp git repos (no network): the
//! prometheus f6beddd492fd shape, where a new test calls a function that
//! conflicts in another file.

#[path = "../src/test_support.rs"]
mod test_support;

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

struct Sandbox {
    root: PathBuf,
    date: u64,
    yonk: YonkSnapshot,
}

/// A file write on one side.
type Change<'a> = (&'a str, &'a [u8]);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!(
            "yonk-bench-crossfile-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo"] {
            enospc::io_ok(
                std::fs::create_dir_all(root.join(d)),
                "creating the test sandbox",
            );
        }
        let yonk = YonkSnapshot::new(&root.join("bin"));
        let sb = Sandbox {
            root,
            date: 1_700_000_000,
            yonk,
        };
        sb.git(&["init", "-q", "-b", "main"]);
        sb
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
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
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env_remove("YONK_STATS");
    }

    fn git_out(&self, args: &[&str]) -> Output {
        let mut c = Command::new("git");
        c.current_dir(self.repo()).args(args);
        self.env(&mut c);
        let date = format!("@{} +0000", self.date);
        c.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        enospc::output_ok(c.output(), "running git")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn apply(&mut self, changes: &[Change<'_>], msg: &str) {
        for (path, content) in changes {
            enospc::io_ok(
                std::fs::write(self.repo().join(path), content),
                "writing a test file",
            );
        }
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Branch `name` off main with `theirs`, commit `ours` on main, and merge
    /// (git must conflict); the human resolution takes theirs. Returns the
    /// merge commit.
    fn conflict(&mut self, name: &str, ours: &[Change<'_>], theirs: &[Change<'_>]) -> String {
        self.git(&["checkout", "-q", "-b", name]);
        self.apply(theirs, &format!("{name}: theirs"));
        self.git(&["checkout", "-q", "main"]);
        self.apply(ours, &format!("{name}: ours"));
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", name]);
        assert!(!out.status.success(), "expected git to conflict on {name}");
        let mut args = vec!["checkout", name, "--"];
        args.extend(theirs.iter().map(|(p, _)| *p));
        self.git(&args);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-edit"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn bench(&self, args: &[&str]) -> String {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).arg("bench").args(args);
        self.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn bench_json(&self) -> Value {
        serde_json::from_str(&self.bench(&["--json"])).expect("valid JSON")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(rel: &str) -> Vec<u8> {
    let p = test_support::manifest_dir()
        .join("../../tests/fixtures/go_crossfile_dropped_field")
        .join(rel);
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

const TEST_GO: &str = "cmd/prometheus/features_test.go";
const MAIN_GO: &str = "cmd/prometheus/main.go";
const PARSE_GO: &str = "promql/parser/parse.go";

/// One version of the prometheus case (as in `merge_check_hooks.rs`).
fn prometheus(v: &str) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (TEST_GO, fixture(&format!("{v}.go"))),
        (MAIN_GO, fixture(&format!("crossfile/{v}/{MAIN_GO}"))),
        (PARSE_GO, fixture(&format!("crossfile/{v}/{PARSE_GO}"))),
    ]
}

fn changes<'a>(v: &'a [(&'static str, Vec<u8>)]) -> Vec<Change<'a>> {
    v.iter().map(|(p, c)| (*p, c.as_slice())).collect()
}

fn merge<'a>(doc: &'a Value, commit: &str) -> &'a Value {
    doc["merges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["commit"] == commit)
        .unwrap_or_else(|| panic!("no merge {commit} in {doc:#}"))
}

#[test]
fn prometheus_cross_file_link_is_caught_not_removed() {
    let mut sb = Sandbox::new("prometheus");
    for d in ["cmd/prometheus", "promql/parser"] {
        enospc::io_ok(
            std::fs::create_dir_all(sb.repo().join(d)),
            "creating the test sandbox",
        );
    }
    let base = prometheus("base");
    sb.apply(&changes(&base), "base");
    // A control merge in the same repo: both sides append a different
    // Python function, which Yonk merges with no link.
    sb.apply(&[("m.py", b"def a():\n    return 1\n")], "py base");
    let control = sb.conflict(
        "funcs",
        &[(
            "m.py",
            b"def a():\n    return 1\n\n\ndef b():\n    return 2\n",
        )],
        &[(
            "m.py",
            b"def a():\n    return 1\n\n\ndef c():\n    return 3\n",
        )],
    );
    let (ours, theirs) = (prometheus("ours"), prometheus("theirs"));
    let case = sb.conflict("crossfile", &changes(&ours), &changes(&theirs));

    let doc = sb.bench_json();
    let m = merge(&doc, &case);
    // git conflicts the test file and main.go; Yonk keeps git's conflict on
    // the test file (its new tests call `setFeatureListOptions`, which
    // conflicts in main.go), so it is caught, not removed.
    let git: Vec<&str> = m["git_conflicted_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(git.contains(&TEST_GO) && git.contains(&MAIN_GO), "{doc:#}");
    assert_eq!(m["crossfile_caught"], 1, "{doc:#}");
    assert_eq!(m["crossfile_caught_files"][0], TEST_GO, "{doc:#}");
    let removed: Vec<&str> = m["removed_vs_human"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert!(!removed.contains(&TEST_GO), "{doc:#}");
    let link = &m["crossfile_links"][0];
    assert_eq!(link["kind"], "kept", "{doc:#}");
    assert_eq!(link["file"], TEST_GO, "{doc:#}");
    assert_eq!(link["other"], MAIN_GO, "{doc:#}");
    assert!(
        link["name"]
            .as_str()
            .unwrap()
            .ends_with("setFeatureListOptions"),
        "{doc:#}"
    );
    // No conflict added, and the summary counts the one link.
    assert_eq!(doc["summary"]["conflicts_added"], 0, "{doc:#}");
    assert_eq!(doc["summary"]["crossfile_caught"], 1, "{doc:#}");
    assert_eq!(doc["summary"]["crossfile_flagged"], 0, "{doc:#}");

    // The control merge has no link, and its conflict is removed.
    let c = merge(&doc, &control);
    assert_eq!(c["crossfile_caught"], 0, "{doc:#}");
    assert_eq!(c["crossfile_links"].as_array().map(Vec::len), Some(0));
    assert_eq!(c["conflicts_removed"], 1, "{doc:#}");

    // `--why` gives the kept file its own reason, naming the linked file and
    // entity (bead yonk-n6aw); the control merge's file keeps its own.
    let doc: Value = serde_json::from_str(&sb.bench(&["--json", "--why"])).expect("valid JSON");
    let why = &merge(&doc, &case)["why"];
    let test = why
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == TEST_GO)
        .unwrap_or_else(|| panic!("{why:#}"));
    assert_eq!(test["reason"], "crossfile_kept", "{why:#}");
    let detail = test["detail"].as_str().unwrap();
    assert!(
        detail.starts_with(&format!("{MAIN_GO}::")) && detail.ends_with("setFeatureListOptions"),
        "{detail}"
    );
    let main = why
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == MAIN_GO)
        .unwrap_or_else(|| panic!("{why:#}"));
    assert_ne!(main["reason"], "crossfile_kept", "{why:#}");
    assert_eq!(doc["why"]["counts"]["crossfile_kept"], 1, "{doc:#}");
    assert_eq!(
        doc["why"]["examples"]["crossfile_kept"][0]["path"], TEST_GO,
        "{doc:#}"
    );
    let text = sb.bench(&["--why"]);
    let row = text
        .lines()
        .find(|l| l.trim_start().starts_with("crossfile_kept "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(row.trim_end().ends_with(" 1"), "{row}");

    // The text report names the link.
    let text = sb.bench(&[]);
    assert!(
        text.contains("Cross-file conflict links: 1 caught"),
        "{text}"
    );
    assert!(text.contains(&format!("{TEST_GO} (kept)")), "{text}");
}
