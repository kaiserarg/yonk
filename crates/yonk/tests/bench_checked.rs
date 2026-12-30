//! `yonk bench` runs `yonk check` on every conflict Yonk removed, end to
//! end on synthetic temp git repos (no network).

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
            std::env::temp_dir().join(format!("yonk-bench-checked-{name}-{}", std::process::id()));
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

#[test]
fn bench_check_flags_rename_vs_caller() {
    // The express c319fe260ade shape: one side renames a helper (fixing its
    // spelling) and updates its caller; the other adds a new caller of the
    // old name right next to it. Git conflicts; Yonk merges cleanly and the
    // new caller is left calling a function that no longer exists. The
    // helper lives in another file, as in express: the merge's own
    // validation (yonk-slg.3) sees one file at a time and rejects the
    // same-file shape, so only the bench's cross-file check catches this.
    let mut sb = Sandbox::new("rename");
    let lib = "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let lib_ours = "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n";
    let base = "function init(app) { setPrototyeOf(app, {}); }\n";
    let ours = "function init(app) { setPrototypeOf(app, {}); }\n";
    let theirs = "function handle(req, res) { setPrototyeOf(req, {}); setPrototyeOf(res, {}); }\n\
                  function init(app) { setPrototyeOf(app, {}); }\n";
    sb.apply(
        &[
            ("lib.js", Some(lib.as_bytes())),
            ("app.js", Some(base.as_bytes())),
        ],
        "base",
    );
    let commit = sb.conflict(
        "rename",
        &[
            ("lib.js", Some(lib_ours.as_bytes())),
            ("app.js", Some(ours.as_bytes())),
        ],
        &[("app.js", Some(theirs.as_bytes()))],
    );
    let v = sb.bench_json();
    let m = &v["merges"][0];
    assert_eq!(
        m["conflicts_removed"], 1,
        "Yonk must remove the conflict: {m:#}"
    );
    assert_eq!(m["removed_flagged"], 1, "{m:#}");
    assert_eq!(v["summary"]["removed_flagged"], 1);
    let suspects = v["false_clean_suspects"].as_array().unwrap();
    assert_eq!(suspects.len(), 1, "{suspects:#?}");
    assert_eq!(suspects[0]["commit"], commit.as_str());
    assert_eq!(suspects[0]["path"], "app.js");
    assert_eq!(suspects[0]["kind"], "broken-reference");
    assert_eq!(suspects[0]["symbol"], "setPrototyeOf");

    let text = sb.bench_text();
    assert!(
        text.contains("1 of 1 removed conflicts flagged by yonk check"),
        "{text}"
    );
    assert!(text.contains("app.js: broken-reference"), "{text}");
}

#[test]
fn bench_check_clean_removal_not_flagged() {
    // Both sides add a different function after the same one: a false
    // conflict for git that Yonk removes, with nothing broken.
    let mut sb = Sandbox::new("benign");
    let f = "def f():\n    return 1\n";
    sb.apply(&[("m.py", Some(f.as_bytes()))], "base");
    let ours = format!("{f}\n\ndef b():\n    return f() + 2\n");
    let theirs = format!("{f}\n\ndef c():\n    return f() + 3\n");
    sb.conflict(
        "add",
        &[("m.py", Some(ours.as_bytes()))],
        &[("m.py", Some(theirs.as_bytes()))],
    );
    let v = sb.bench_json();
    let m = &v["merges"][0];
    assert_eq!(m["conflicts_removed"], 1, "{m:#}");
    assert_eq!(m["removed_flagged"], 0, "{m:#}");
    assert_eq!(v["summary"]["removed_flagged"], 0);
    assert_eq!(v["false_clean_suspects"], serde_json::json!([]));
    let text = sb.bench_text();
    assert!(
        text.contains("0 of 1 removed conflicts flagged by yonk check"),
        "{text}"
    );
}

#[test]
fn bench_check_reads_unchanged_go_mod_from_the_repository() {
    // Bead yonk-4wex: the bench's check reads the unchanged `go.mod`, so a
    // Go import resolves exactly, as in `yonk check`. Ours adds a parameter
    // to `util.F`; both sides add a function at the end of `cmd/main.go`
    // (a false conflict Yonk removes), theirs calling `util.F(1)`. The call
    // is a break only when `util` is the module's own package; the suffix
    // rule alone flagged both imports.
    for (imp, broken) in [
        ("example.com/m/util", true),
        ("github.com/other/util", false),
    ] {
        let mut sb = Sandbox::new(&format!("gomod-{broken}"));
        let main =
            format!("package main\n\nimport \"{imp}\"\n\nfunc Main() int {{\n\treturn 0\n}}\n");
        for d in ["util", "cmd"] {
            enospc::io_ok(
                std::fs::create_dir_all(sb.repo().join(d)),
                "creating the test sandbox",
            );
        }
        sb.apply(
            &[
                ("go.mod", Some(b"module example.com/m\n\ngo 1.22\n")),
                (
                    "util/util.go",
                    Some(b"package util\n\nfunc F(a int) int {\n\treturn a\n}\n"),
                ),
                ("cmd/main.go", Some(main.as_bytes())),
            ],
            "base",
        );
        let ours = format!("{main}\nfunc B() int {{\n\treturn 2\n}}\n");
        let theirs = format!("{main}\nfunc C() int {{\n\treturn util.F(1)\n}}\n");
        sb.conflict(
            "call",
            &[
                (
                    "util/util.go",
                    Some(b"package util\n\nfunc F(a, b int) int {\n\treturn a + b\n}\n"),
                ),
                ("cmd/main.go", Some(ours.as_bytes())),
            ],
            &[("cmd/main.go", Some(theirs.as_bytes()))],
        );
        let v = sb.bench_json();
        let m = &v["merges"][0];
        assert_eq!(m["conflicts_removed"], 1, "{imp}: {m:#}");
        let suspects = v["false_clean_suspects"].as_array().unwrap();
        let arity: Vec<&Value> = suspects
            .iter()
            .filter(|s| s["kind"] == "arity-mismatch")
            .collect();
        assert_eq!(!arity.is_empty(), broken, "{imp}: {suspects:#?}");
        if let Some(s) = arity.first() {
            assert_eq!(s["path"], "cmd/main.go");
        }
    }
}

#[test]
fn bench_check_knows_an_emptied_embedded_file_is_still_there() {
    // Ours empties or deletes `a/page.txt`, theirs embeds it, and both add a
    // function to the Go file (a false conflict Yonk removes). Go embeds an
    // empty file, so only the deletion is a break.
    for delete in [false, true] {
        let mut sb = Sandbox::new(&format!("embed-{delete}"));
        enospc::io_ok(
            std::fs::create_dir_all(sb.repo().join("a")),
            "creating the test sandbox",
        );
        let go = "package a\n\nimport _ \"embed\"\n\nfunc A() int {\n\treturn 0\n}\n";
        sb.apply(
            &[
                ("go.mod", Some(b"module example.com/m\n\ngo 1.22\n")),
                ("a/page.txt", Some(b"page\n")),
                ("a/embed.go", Some(go.as_bytes())),
            ],
            "base",
        );
        let ours = format!("{go}\nfunc B() int {{\n\treturn 2\n}}\n");
        let theirs = format!("{go}\n//go:embed page.txt\nvar Page string\n");
        sb.conflict(
            "embed",
            &[
                ("a/page.txt", (!delete).then_some(&b""[..])),
                ("a/embed.go", Some(ours.as_bytes())),
            ],
            &[("a/embed.go", Some(theirs.as_bytes()))],
        );
        let v = sb.bench_json();
        let m = &v["merges"][0];
        assert_eq!(m["conflicts_removed"], 1, "delete {delete}: {m:#}");
        let suspects = v["false_clean_suspects"].as_array().unwrap();
        let symbols: Vec<&str> = suspects.iter().filter_map(|s| s["symbol"].as_str()).collect();
        let want: &[&str] = if delete { &["a/page.txt"] } else { &[] };
        assert_eq!(symbols, want, "delete {delete}: {suspects:#?}");
    }
}
