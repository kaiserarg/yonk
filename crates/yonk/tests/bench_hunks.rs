//! `yonk bench` hunk counts, end to end on synthetic temp git repos (no
//! network): conflict blocks and conflicted lines with git and with Yonk.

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

/// A file change on one side: write it, or delete it (`None`).
type Change<'a> = (&'a str, Option<&'a [u8]>);

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-bench-hunks-{name}-{}", std::process::id()));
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

    fn apply(&mut self, changes: &[Change<'_>], msg: &str) {
        for (path, content) in changes {
            let p = self.repo().join(path);
            match content {
                Some(bytes) => enospc::io_ok(std::fs::write(p, bytes), "writing a test file"),
                None => enospc::io_ok(std::fs::remove_file(p), "deleting a test file"),
            }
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
        let kept: Vec<&str> = theirs
            .iter()
            .filter(|(_, c)| c.is_some())
            .map(|(p, _)| *p)
            .collect();
        if !kept.is_empty() {
            let mut args = vec!["checkout", name, "--"];
            args.extend(kept);
            self.git(&args);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-edit"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn bench_json(&self) -> Value {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).args(["bench", "--json"]);
        self.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("valid JSON")
    }

    fn bench_text(&self) -> String {
        let mut c = self.yonk.command();
        c.current_dir(self.repo()).args(["bench"]);
        self.env(&mut c);
        let out = enospc::output_ok(c.output(), "running yonk bench");
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `n` numbered lines, with the given lines (1-based) replaced.
fn numbered(n: usize, changed: &[(usize, &str)]) -> Vec<u8> {
    let mut out = String::new();
    for i in 1..=n {
        match changed.iter().find(|(l, _)| *l == i) {
            Some((_, t)) => out.push_str(&format!("{t}\n")),
            None => out.push_str(&format!("line {i}\n")),
        }
    }
    out.into_bytes()
}

fn counts(v: &Value) -> [u64; 4] {
    [
        "git_hunks",
        "yonk_hunks",
        "git_conflict_lines",
        "yonk_conflict_lines",
    ]
    .map(|k| v[k].as_u64().unwrap_or_else(|| panic!("{k} in {v:#}")))
}

#[test]
fn bench_hunks_counts_markers() {
    let mut sb = Sandbox::new("markers");
    let base = numbered(30, &[]);
    sb.apply(
        &[
            (".gitattributes", Some(b"big.txt conflict-marker-size=10\n")),
            ("one.txt", Some(b"a\n")),
            ("three.txt", Some(&base)),
            ("big.txt", Some(&base)),
            ("gone.txt", Some(b"x\n")),
            ("calm.txt", Some(b"same\n")),
        ],
        "base",
    );
    let ours3 = numbered(30, &[(1, "ours 1"), (15, "ours 15"), (30, "ours 30")]);
    let theirs3 = numbered(30, &[(1, "theirs 1"), (15, "theirs 15"), (30, "theirs 30")]);
    let ours_big = numbered(30, &[(10, "ours 10")]);
    let theirs_big = numbered(30, &[(10, "theirs 10"), (11, "theirs 11")]);
    sb.conflict(
        "x",
        &[
            ("one.txt", Some(b"b\n")),
            ("three.txt", Some(&ours3)),
            ("big.txt", Some(&ours_big)),
            // Deleted against a change: conflicted, but no markers (0 hunks).
            ("gone.txt", None),
        ],
        &[
            ("one.txt", Some(b"c\n")),
            ("three.txt", Some(&theirs3)),
            ("big.txt", Some(&theirs_big)),
            ("gone.txt", Some(b"y\n")),
        ],
    );
    let v = sb.bench_json();
    let m = &v["merges"][0];
    assert_eq!(
        m["git_conflicted_files"].as_array().unwrap().len(),
        4,
        "{m:#}"
    );
    // one.txt: 1 hunk, 2 lines; three.txt: 3 hunks, 6 lines; big.txt (marker
    // size 10; with the default size 7 it would count 0): 1 hunk over lines 10
    // and 11, 4 lines; gone.txt: 0. Yonk merges text files as
    // git does, with git's marker size, so its counts are the same.
    assert_eq!(counts(m), [5, 5, 12, 12], "{m:#}");
    assert_eq!(counts(&v["summary"]), [5, 5, 12, 12]);

    let text = sb.bench_text();
    assert!(
        text.contains(
            "Conflict hunks: 5 with git, 5 with Yonk; conflicted lines: 12 with git, 12 with Yonk."
        ),
        "{text}"
    );
}

#[test]
fn bench_hunks_reduced_but_not_removed() {
    let mut sb = Sandbox::new("reduced");
    let f = "def f():\n    return 1\n";
    let g = "def g():\n    return 2\n";
    let h = "def h():\n    return 3\n";
    let base = format!("{f}\n\n{g}\n\n{h}");
    sb.apply(&[("m.py", Some(base.as_bytes()))], "base");
    // Each side adds its own function after f and after g (false conflicts
    // for git, clean for Yonk), and both change h's body (a real conflict).
    let side = |tag: &str, ret: u32| {
        format!(
            "{f}\n\ndef {tag}_a():\n    return 10\n\n\n{g}\n\ndef {tag}_b():\n    return 20\n\n\ndef h():\n    return {ret}\n"
        )
    };
    let ours = side("ours", 4);
    let theirs = side("theirs", 5);
    sb.conflict(
        "x",
        &[("m.py", Some(ours.as_bytes()))],
        &[("m.py", Some(theirs.as_bytes()))],
    );
    let v = sb.bench_json();
    let m = &v["merges"][0];
    // Still conflicted for both, so no file-level progress...
    assert_eq!(m["git_conflicted_files"], serde_json::json!(["m.py"]));
    assert_eq!(m["yonk_conflicted_files"], serde_json::json!(["m.py"]));
    assert_eq!(m["conflicts_removed"], 0);
    // ...but Yonk leaves 1 hunk where git leaves 3.
    let [git_hunks, yonk_hunks, git_lines, yonk_lines] = counts(m);
    assert_eq!((git_hunks, yonk_hunks), (3, 1), "{m:#}");
    assert!(yonk_lines < git_lines, "{m:#}");
    assert_eq!(counts(&v["summary"]), counts(m));
}
