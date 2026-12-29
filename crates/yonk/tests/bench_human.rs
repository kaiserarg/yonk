//! `yonk bench` human-resolution score, end to end through the CLI on
//! synthetic temp git repos (no network): Yonk's clean results compared with
//! the file the human committed, exactly and ignoring whitespace, and the
//! differing files listed as false clean candidates in `--json`.

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

struct Sandbox {
    root: PathBuf,
    date: u64,
    /// This sandbox's snapshot of the yonk binary under test.
    yonk: YonkSnapshot,
}

const A: &str = "def a():\n    return 1\n";

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-human-{name}-{}", std::process::id()));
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

    fn write(&self, name: &str, text: &str) {
        enospc::io_ok(
            std::fs::write(self.repo().join(name), text),
            "writing a test file",
        );
    }

    fn commit(&mut self, msg: &str) {
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// A false conflict on m.py (both sides append a different function)
    /// that Yonk resolves; the human commits `resolution`. Returns the merge.
    fn false_conflict(&mut self, resolution: &str) -> String {
        self.write("m.py", A);
        self.commit("base");
        self.git(&["checkout", "-q", "-b", "side"]);
        self.write("m.py", &format!("{A}\n\ndef c():\n    return 3\n"));
        self.commit("add c");
        self.git(&["checkout", "-q", "main"]);
        self.write("m.py", &format!("{A}\n\ndef b():\n    return 2\n"));
        self.commit("add b");
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        assert!(!out.status.success(), "expected git to conflict");
        self.write("m.py", resolution);
        self.commit("merge side");
        self.git(&["rev-parse", "HEAD"])
    }

    fn yonk_bench(&self, args: &[&str]) -> Output {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).arg("bench").args(args);
        self.env(&mut c);
        enospc::output_ok(c.output(), "running yonk bench")
    }

    fn bench_json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.yonk_bench(&all);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("bench --json prints JSON")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// What Yonk produces for `false_conflict` (both functions kept).
fn yonk_result() -> String {
    format!("{A}\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n")
}

fn counts(v: &Value) -> [u64; 4] {
    [
        v["files_compared"].as_u64().unwrap(),
        v["matches_human"].as_u64().unwrap(),
        v["matches_human_ws"].as_u64().unwrap(),
        v["differs_from_human"].as_u64().unwrap(),
    ]
}

fn stdout(out: &Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn bench_human_exact_match() {
    let mut sb = Sandbox::new("exact");
    sb.false_conflict(&yonk_result());

    let v = sb.bench_json(&[]);
    assert_eq!(v["summary"]["conflicts_removed"], 1, "{v:#}");
    let human = &v["human"];
    assert_eq!(counts(human), [1, 1, 0, 0], "{v:#}");
    assert_eq!(human["false_clean_candidates"], serde_json::json!([]));

    // The text report carries the same score.
    let text = stdout(&sb.yonk_bench(&[]));
    assert!(
        text.contains("Human resolution: 1 of 1 conflicts Yonk removed match exactly, 0 more ignoring whitespace, 0 differ"),
        "{text}"
    );
}

#[test]
fn bench_human_whitespace_only_difference() {
    let mut sb = Sandbox::new("ws");
    // Same code; the human left a trailing space and an extra blank line.
    let human = yonk_result().replace("return 2\n", "return 2  \n\n");
    sb.false_conflict(&human);
    let v = sb.bench_json(&[]);
    assert_eq!(counts(&v["human"]), [1, 0, 1, 0], "{v:#}");
    assert_eq!(v["human"]["false_clean_candidates"], serde_json::json!([]));
}

#[test]
fn bench_human_differs_is_reported() {
    let mut sb = Sandbox::new("differs");
    // The human edited the merge result: kept only b.
    let merge = sb.false_conflict(&format!("{A}\n\ndef b():\n    return 2\n"));

    let v = sb.bench_json(&[]);
    let human = &v["human"];
    assert_eq!(counts(human), [1, 0, 0, 1], "{v:#}");
    assert_eq!(
        human["false_clean_candidates"],
        serde_json::json!([{ "commit": merge, "path": "m.py", "class": "content" }])
    );
    // Bead yonk-slg.65: Yonk kept `def c()`, which only theirs added, and the
    // human dropped it: a content difference, read against both parents.
    assert_eq!(
        human["differences"],
        serde_json::json!({"whitespace_only": 0, "order_only": 0, "human_only_edit": 0, "content": 1})
    );

    let text = stdout(&sb.yonk_bench(&[]));
    assert!(
        text.contains(
            "1 differ (false clean candidates): 0 order only, 0 human-only edits, 1 content."
        ),
        "{text}"
    );
    assert!(
        text.contains(&format!("  {}  m.py  (content)\n", &merge[..12])),
        "{text}"
    );
}

#[test]
fn bench_human_no_removed_conflict_prints_nothing() {
    let mut sb = Sandbox::new("none");
    sb.write("m.py", A);
    sb.commit("base");
    let v = sb.bench_json(&[]);
    assert_eq!(counts(&v["human"]), [0, 0, 0, 0], "{v:#}");
    let text = stdout(&sb.yonk_bench(&[]));
    assert!(!text.contains("Human resolution"), "{text}");
}
