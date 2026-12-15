//! `yonk save` intent commits (bead yonk-5ns.6): the built binary commits
//! with `Yonk-Entities:`, `Yonk-Intent:` and `Bead:` trailers in a temp repo,
//! git parses them back, and a conflict packet built from two intent
//! commits shows both intents. Local git only.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use test_support::TempDir;

const PY: &str =
    "def total(xs):\n    return sum(xs)\n\n\ndef greet(name):\n    return 'hi ' + name\n";

struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new() -> Self {
        let r = Repo {
            dir: TempDir::new("save-cli"),
        };
        r.git(&["init", "-q", "-b", "main"]);
        let driver = format!(
            "'{}' merge --marker-size %L %O %A %B %P",
            env!("CARGO_BIN_EXE_yonk")
        );
        r.git(&["config", "merge.yonk.driver", &driver]);
        r.write(".gitattributes", "*.py merge=yonk\n");
        r.write("src/app.py", PY);
        r.write("notes.txt", "hello\n");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "base"]);
        r
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
            .env("GIT_CONFIG_VALUE_0", "false");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        let out = self.yonk(args);
        assert_eq!(
            out.status.code(),
            Some(code),
            "yonk {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The trailers git itself parses from HEAD's message.
    fn git_trailers(&self) -> String {
        let msg = self.git(&["log", "-1", "--format=%B"]);
        let mut c = self.cmd("git");
        c.args(["interpret-trailers", "--parse"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(msg.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    }
}

#[test]
fn save_writes_trailers_that_parse_back() {
    let r = Repo::new();
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 1"));
    r.write("notes.txt", "changed\n");
    r.write("untracked.py", "def u():\n    return 1\n");
    let doc = r.json(
        &[
            "save",
            "--json",
            "--bead",
            "yonk-42",
            "fix: count one more\n\nBecause the total was short.",
        ],
        0,
    );
    assert_eq!(doc["schema"], "yonk/save");
    assert_eq!(doc["saved"], true);
    assert_eq!(doc["entities"], serde_json::json!(["src/app.py::total"]));
    assert_eq!(doc["intent"], "fix: count one more");
    assert_eq!(doc["bead"], "yonk-42");
    let head = r.git(&["rev-parse", "HEAD"]);
    assert_eq!(doc["commit"], head.trim());

    // The commit holds the tracked changes, not the untracked file.
    let files = r.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files.trim(), "notes.txt\nsrc/app.py");
    assert!(r
        .git(&["status", "--porcelain"])
        .contains("?? untracked.py"));

    // Parsed back by yonk-core and by git.
    let msg = r.git(&["log", "-1", "--format=%B"]);
    assert!(msg.starts_with("fix: count one more\n\nBecause the total was short.\n\n"));
    let t = yonk_core::trailers::parse(&msg);
    assert_eq!(t.entities, ["src/app.py::total"]);
    assert_eq!(t.intent.as_deref(), Some("fix: count one more"));
    assert_eq!(t.bead.as_deref(), Some("yonk-42"));
    assert_eq!(
        r.git_trailers(),
        "Yonk-Entities: src/app.py::total\n\
         Yonk-Intent: fix: count one more\n\
         Bead: yonk-42\n"
    );

    // Text output names the commit and its trailers.
    r.write(
        "src/app.py",
        &PY.replace("sum(xs)", "sum(xs) + 1")
            .replace("'hi '", "'hello '"),
    );
    let out = r.yonk(&["save", "--intent", "be friendlier", "feat: warmer greeting"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("saved "), "{text}");
    assert!(
        text.contains("  Yonk-Entities: src/app.py::greet\n"),
        "{text}"
    );
    assert!(text.contains("  Yonk-Intent: be friendlier\n"), "{text}");
    assert!(!text.contains("Bead:"), "{text}");
    let msg = r.git(&["log", "-1", "--format=%B"]);
    assert_eq!(
        yonk_core::trailers::intent_of(&msg).as_deref(),
        Some("be friendlier")
    );
    assert_eq!(
        r.git(&["log", "-1", "--format=%s"]).trim(),
        "feat: warmer greeting"
    );
}

#[test]
fn staged_dry_run_and_nothing_to_save() {
    let r = Repo::new();
    // Nothing changed: exit 1, nothing committed.
    let doc = r.json(&["save", "--json", "fix: nothing"], 1);
    assert_eq!(doc["saved"], false);
    assert_eq!(doc["commit"], Value::Null);
    assert_eq!(r.git(&["rev-list", "--count", "HEAD"]).trim(), "1");

    // A dry run reports the entities and stages and commits nothing.
    r.write("src/app.py", &PY.replace("'hi '", "'hello '"));
    let doc = r.json(&["--dry-run", "save", "--json", "feat: greet"], 0);
    assert_eq!(doc["saved"], false);
    assert_eq!(doc["dry_run"], true);
    assert_eq!(doc["entities"], serde_json::json!(["src/app.py::greet"]));
    assert!(doc["message"]
        .as_str()
        .unwrap()
        .ends_with("\n\nYonk-Entities: src/app.py::greet\nYonk-Intent: feat: greet\n"));
    assert_eq!(r.git(&["diff", "--cached", "--name-only"]), "");
    assert_eq!(r.git(&["rev-list", "--count", "HEAD"]).trim(), "1");

    // --staged commits the index only, and exits 1 when it is empty.
    let doc = r.json(&["save", "--json", "--staged", "feat: greet"], 1);
    assert_eq!(doc["saved"], false);
    r.write("notes.txt", "staged\n");
    r.git(&["add", "notes.txt"]);
    let doc = r.json(&["save", "--json", "--staged", "docs: notes"], 0);
    assert_eq!(doc["saved"], true);
    assert_eq!(doc["entities"], serde_json::json!([]));
    let files = r.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert_eq!(files.trim(), "notes.txt");
    assert!(r.git(&["status", "--porcelain"]).contains(" M src/app.py"));

    // Bad input is an error, not a panic.
    assert_eq!(r.yonk(&["save", "  \n "]).status.code(), Some(2));
    assert_eq!(
        r.yonk(&["save", "--bead", "a b", "x"]).status.code(),
        Some(2)
    );
}

#[test]
fn a_packet_from_two_intent_commits_shows_both_intents() {
    let r = Repo::new();
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 1"));
    let out = r.yonk(&[
        "save",
        "--intent",
        "count the shipping item",
        "theirs: count one more",
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/app.py", &PY.replace("sum(xs)", "sum(xs) + 2"));
    let out = r.yonk(&[
        "save",
        "--intent",
        "count tax and tip",
        "--bead",
        "b-7",
        "ours: count two more",
    ]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let merge = r.git_out(&["merge", "-q", "other"]);
    assert!(!merge.status.success(), "the merge must conflict");

    let doc = r.json(&["conflicts", "--json", "src/app.py"], 0);
    let p = &doc["packets"][0];
    assert_eq!(p["path"], "src/app.py", "{doc}");
    assert_eq!(p["intent"]["ours"], "count tax and tip", "{p}");
    assert_eq!(p["intent"]["theirs"], "count the shipping item", "{p}");
    let text = String::from_utf8(r.yonk(&["conflicts", "src/app.py"]).stdout).unwrap();
    assert!(text.contains("ours:   count tax and tip"), "{text}");
    assert!(text.contains("theirs: count the shipping item"), "{text}");
}
