//! `yonk bench --why`, end to end on synthetic temp git repos (no network):
//! every conflict Yonk leaves gets one reason.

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
            std::env::temp_dir().join(format!("yonk-bench-why-{name}-{}", std::process::id()));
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
        c.current_dir(self.repo())
            .args(["bench", "--why", "--json"]);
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
        c.current_dir(self.repo()).args(["bench", "--why"]);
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

/// Every reason; [`bench_why_classifies_each_reason`] makes one file of
/// each but `caught_break` (a unit test in `bench/why.rs` covers that),
/// `crossfile_kept` (`tests/bench_crossfile.rs`) and
/// `overridden_attribute` ([`overridden_in_tree_attribute_is_its_own_reason`])
/// and `repo_attribute` ([`kept_repo_driver_is_its_own_reason`]).
const REASONS: [&str; 12] = [
    "unsupported_file",
    "repo_attribute",
    "overridden_attribute",
    "parse_error",
    "same_entity_both_sides",
    "delete_vs_edit",
    "toplevel_region",
    "delete_vs_change",
    "structured_clash",
    "crossfile_kept",
    "caught_break",
    "other",
];

/// The reasons [`bench_why_classifies_each_reason`] produces once each.
fn made_reasons() -> impl Iterator<Item = &'static str> {
    REASONS.into_iter().filter(|r| {
        ![
            "caught_break",
            "crossfile_kept",
            "overridden_attribute",
            "repo_attribute",
        ]
        .contains(r)
    })
}

/// A `package.json` in npm's layout, with `typescript` at `ts`.
/// The tests move it to `^5.1.0` and `~5.2.0`: a caret against a tilde
/// stays a structured clash (a bump to two carets would take the higher).
fn package_json(ts: &str) -> Vec<u8> {
    format!(
        "{{\n  \"name\": \"app\",\n  \"dependencies\": {{\n    \"left-pad\": \"^1.0.0\",\n    \"typescript\": \"{ts}\"\n  }}\n}}\n"
    )
    .into_bytes()
}

#[test]
fn bench_why_classifies_each_reason() {
    let mut sb = Sandbox::new("each");
    let f1: &[u8] = b"def f():\n    return 1\n";
    let top: &[u8] = b"print(1)\n\n\ndef f():\n    return 1\n";
    let latin1: &[u8] = b"# caf\xe9\nX = 1\n";
    sb.apply(
        &[
            ("notes.txt", Some(b"one\n")),
            ("p.py", Some(f1)),
            ("s.py", Some(f1)),
            ("t.py", Some(top)),
            ("d.py", Some(f1)),
            (
                "e.py",
                Some(b"def f():\n    a = 1\n    b = 2\n    return a\n"),
            ),
            ("o.py", Some(latin1)),
            ("package.json", Some(&package_json("^5.0.0"))),
        ],
        "base",
    );

    let mut expected = Vec::new();
    let c = sb.conflict(
        "txt",
        &[("notes.txt", Some(b"two\n"))],
        &[("notes.txt", Some(b"three\n"))],
    );
    expected.push((c, "notes.txt", "unsupported_file", Some(".txt")));
    let c = sb.conflict(
        "parse",
        &[("p.py", Some(b"def f(:\n    return 2\n"))],
        &[("p.py", Some(b"def f():\n    return 3\n"))],
    );
    expected.push((c, "p.py", "parse_error", None));
    let c = sb.conflict(
        "entity",
        &[("s.py", Some(b"def f():\n    return 2\n"))],
        &[("s.py", Some(b"def f():\n    return 3\n"))],
    );
    expected.push((c, "s.py", "same_entity_both_sides", None));
    let c = sb.conflict(
        "delete-edit",
        &[("e.py", Some(b"def f():\n    a = 1\n    return a\n"))],
        &[(
            "e.py",
            Some(b"def f():\n    a = 1\n    b = 3\n    return a\n"),
        )],
    );
    expected.push((c, "e.py", "delete_vs_edit", None));
    let c = sb.conflict(
        "toplevel",
        &[("t.py", Some(b"print(2)\n\n\ndef f():\n    return 1\n"))],
        &[("t.py", Some(b"print(3)\n\n\ndef f():\n    return 1\n"))],
    );
    expected.push((c, "t.py", "toplevel_region", None));
    let c = sb.conflict(
        "delete",
        &[("d.py", None)],
        &[("d.py", Some(b"def f():\n    return 4\n"))],
    );
    expected.push((c, "d.py", "delete_vs_change", None));
    let c = sb.conflict(
        "latin1",
        &[("o.py", Some(b"# caf\xe9\nX = 2\n"))],
        &[("o.py", Some(b"# caf\xe9\nX = 3\n"))],
    );
    expected.push((c, "o.py", "other", Some("not_utf8")));
    let c = sb.conflict(
        "manifest",
        &[("package.json", Some(&package_json("^5.1.0")))],
        &[("package.json", Some(&package_json("~5.2.0")))],
    );
    expected.push((
        c,
        "package.json",
        "structured_clash",
        Some("package_json:dependencies.typescript"),
    ));

    let v = sb.bench_json();
    let why = &v["why"];
    assert_eq!(why["files"], 8, "{why:#}");
    for r in made_reasons() {
        assert_eq!(why["counts"][r], 1, "{r}: {why:#}");
    }
    assert_eq!(why["counts"]["caught_break"], 0, "{why:#}");
    assert_eq!(why["counts"]["crossfile_kept"], 0, "{why:#}");
    assert_eq!(why["counts"]["overridden_attribute"], 0, "{why:#}");
    assert_eq!(why["counts"]["repo_attribute"], 0, "{why:#}");
    assert_eq!(why["unsupported_files"][".txt"], 1);
    let merges = v["merges"].as_array().unwrap();
    for (commit, path, reason, detail) in &expected {
        let m = merges
            .iter()
            .find(|m| m["commit"] == commit.as_str())
            .unwrap_or_else(|| panic!("merge {commit} replayed"));
        let files = m["why"].as_array().unwrap();
        assert_eq!(files.len(), 1, "{m:#}");
        assert_eq!(files[0]["path"], *path);
        assert_eq!(files[0]["reason"], *reason, "{m:#}");
        assert_eq!(files[0]["detail"].as_str(), *detail, "{m:#}");
        assert_eq!(why["examples"][reason][0]["commit"], commit.as_str());
        assert_eq!(why["examples"][reason][0]["path"], *path);
    }

    let text = sb.bench_text();
    assert!(
        text.contains("Why Yonk still conflicts (8 files):"),
        "{text}"
    );
    for r in made_reasons() {
        let line = text
            .lines()
            .find(|l| l.trim_start().starts_with(r))
            .unwrap_or_else(|| panic!("{r} row in {text}"));
        assert!(line.trim_end().ends_with(" 1"), "{line}");
    }
    assert!(text.contains("Top unsupported files: .txt 1"), "{text}");
}

#[test]
fn bench_why_json_shape() {
    let mut sb = Sandbox::new("shape");
    let names: Vec<String> = (0..22).map(|i| format!("f{i:02}.txt")).collect();
    let base: Vec<Change<'_>> = names
        .iter()
        .map(|n| (n.as_str(), Some(&b"a\n"[..])))
        .collect();
    sb.apply(&base, "base");
    let ours: Vec<Change<'_>> = names
        .iter()
        .map(|n| (n.as_str(), Some(&b"b\n"[..])))
        .collect();
    let theirs: Vec<Change<'_>> = names
        .iter()
        .map(|n| (n.as_str(), Some(&b"c\n"[..])))
        .collect();
    let commit = sb.conflict("many", &ours, &theirs);

    let v = sb.bench_json();
    // The base document is unchanged, `why` comes on top.
    for key in ["version", "summary", "merges", "why"] {
        assert!(v.get(key).is_some(), "missing {key}");
    }
    let why = v["why"].as_object().unwrap();
    let keys: Vec<&str> = why.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "files",
            "counts",
            "unsupported_files",
            "structured_clashes",
            "package_json",
            "examples"
        ]
    );
    assert!(why["structured_clashes"].as_object().unwrap().is_empty());
    assert_eq!(
        why["package_json"],
        serde_json::json!({"classes": {}, "keys": {}})
    );
    assert_eq!(why["files"], 22);
    for r in REASONS {
        assert!(why["counts"][r].is_u64(), "count for {r}");
        assert!(why["examples"][r].is_array(), "examples for {r}");
    }
    assert_eq!(why["counts"]["unsupported_file"], 22);
    assert_eq!(why["unsupported_files"][".txt"], 22);
    let ex = why["examples"]["unsupported_file"].as_array().unwrap();
    assert_eq!(ex.len(), 20, "examples are capped at 20");
    for e in ex {
        assert_eq!(e["commit"], commit.as_str());
        let keys: Vec<&str> = e.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["commit", "path"]);
    }
    let merge = &v["merges"][0];
    let files = merge["why"].as_array().unwrap();
    assert_eq!(files.len(), 22, "per-merge list is not capped");
    let keys: Vec<&str> = files[0]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, ["path", "reason", "detail"]);
}

#[test]
fn bench_without_why_has_no_why_key() {
    let mut sb = Sandbox::new("off");
    sb.apply(&[("n.txt", Some(b"a\n"))], "base");
    sb.conflict("x", &[("n.txt", Some(b"b\n"))], &[("n.txt", Some(b"c\n"))]);
    let mut c = sb.yonk.command();
    c.current_dir(sb.repo()).args(["bench", "--json"]);
    sb.env(&mut c);
    let out = enospc::output_ok(c.output(), "running yonk bench");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v.get("why").is_none());
    assert!(v["merges"][0].get("why").is_none());
}

#[test]
fn structured_clash_names_key() {
    let mut sb = Sandbox::new("clash");
    sb.apply(&[("package.json", Some(&package_json("^5.0.0")))], "base");
    let commit = sb.conflict(
        "ts",
        &[("package.json", Some(&package_json("^5.1.0")))],
        &[("package.json", Some(&package_json("~5.2.0")))],
    );

    let v = sb.bench_json();
    let why = &v["why"];
    assert_eq!(why["counts"]["structured_clash"], 1, "{why:#}");
    assert_eq!(why["counts"]["other"], 0, "{why:#}");
    let key = "package_json:dependencies.typescript";
    assert_eq!(why["structured_clashes"][key], 1, "{why:#}");
    assert_eq!(why["examples"]["structured_clash"][0]["commit"], commit);
    let files = v["merges"][0]["why"].as_array().unwrap();
    assert_eq!(files[0]["path"], "package.json");
    assert_eq!(files[0]["reason"], "structured_clash");
    assert_eq!(files[0]["detail"], key);
    assert_eq!(
        files[0]["keys"],
        serde_json::json!(["dependencies.typescript"])
    );
    assert_eq!(why["package_json"]["classes"]["dependencies"], 1, "{why:#}");
    assert_eq!(why["package_json"]["keys"]["dependencies.*"], 1, "{why:#}");

    let text = sb.bench_text();
    assert!(
        text.contains("Top structured clash formats: package_json 1\n"),
        "{text}"
    );
    assert!(
        text.contains("package.json clashes by kind: dependencies 1\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("Top structured clash keys: {key} 1\n")),
        "{text}"
    );
}

/// Every file Yonk leaves conflicted has exactly one reason: the counts sum
/// to the run's conflicted files, merge by merge and in total.
#[test]
fn reason_counts_sum_to_conflicted_files() {
    let mut sb = Sandbox::new("sum");
    let f1: &[u8] = b"def f():\n    return 1\n";
    sb.apply(
        &[
            ("package.json", Some(&package_json("^5.0.0"))),
            ("CHANGELOG.md", Some(b"# Changelog\n\n## 1.0\n\n- one\n")),
            ("s.py", Some(f1)),
            ("n.txt", Some(b"a\n")),
            ("d.py", Some(f1)),
        ],
        "base",
    );
    sb.conflict(
        "mixed",
        &[
            ("package.json", Some(&package_json("^5.1.0"))),
            ("CHANGELOG.md", Some(b"# Changelog\n\n## 1.0\n\n- uno\n")),
            ("s.py", Some(b"def f():\n    return 2\n")),
            ("n.txt", Some(b"b\n")),
            ("d.py", None),
        ],
        &[
            ("package.json", Some(&package_json("~5.2.0"))),
            ("CHANGELOG.md", Some(b"# Changelog\n\n## 1.0\n\n- eins\n")),
            ("s.py", Some(b"def f():\n    return 3\n")),
            ("n.txt", Some(b"c\n")),
            ("d.py", Some(b"def f():\n    return 4\n")),
        ],
    );
    sb.conflict(
        "again",
        &[("n.txt", Some(b"d\n"))],
        &[("n.txt", Some(b"e\n"))],
    );

    let v = sb.bench_json();
    let why = &v["why"];
    let yonk_conflicts = v["summary"]["yonk_conflicts"].as_u64().unwrap();
    assert_eq!(yonk_conflicts, 6, "{v:#}");
    let sum: u64 = REASONS
        .iter()
        .map(|r| why["counts"][r].as_u64().unwrap())
        .sum();
    assert_eq!(sum, yonk_conflicts, "{why:#}");
    assert_eq!(why["files"], yonk_conflicts);
    let clashes: u64 = why["structured_clashes"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| n.as_u64().unwrap())
        .sum();
    assert_eq!(clashes, why["counts"]["structured_clash"].as_u64().unwrap());
    for m in v["merges"].as_array().unwrap() {
        let listed = m["why"].as_array().unwrap().len();
        assert_eq!(
            listed,
            m["yonk_conflicted_files"].as_array().unwrap().len(),
            "{m:#}"
        );
    }

    let text = sb.bench_text();
    let rows: usize = REASONS
        .iter()
        .map(|r| {
            let line = text
                .lines()
                .find(|l| l.trim_start().starts_with(r))
                .unwrap_or_else(|| panic!("{r} row in {text}"));
            line.split_whitespace()
                .last()
                .unwrap()
                .parse::<usize>()
                .unwrap()
        })
        .sum();
    assert_eq!(rows, 6, "{text}");
    assert!(
        text.contains("Why Yonk still conflicts (6 files):"),
        "{text}"
    );
}

/// Whether this git reads attributes from a tree (`GIT_ATTR_SOURCE`, 2.42+).
fn git_has_attr_source(sb: &Sandbox) -> bool {
    let v = sb.git(&["--version"]);
    let mut nums = v
        .split_whitespace()
        .nth(2)
        .unwrap_or("")
        .split('.')
        .map(|n| n.parse::<u32>().unwrap_or(0));
    let (major, minor) = (nums.next().unwrap_or(0), nums.next().unwrap_or(0));
    (major, minor) >= (2, 42)
}

/// Bead yonk-snxi: a file whose in-tree `merge` attribute Yonk overrode,
/// and that plain git merged cleanly under it, is `overridden_attribute`
/// with the repo's setting as the detail, not a leftover of Yonk's merge.
#[test]
fn overridden_in_tree_attribute_is_its_own_reason() {
    let mut sb = Sandbox::new("overridden");
    if !git_has_attr_source(&sb) {
        eprintln!("skipped: git older than 2.42 skips such merges in the replay");
        return;
    }
    // The later `zz.py merge=text` line overlaps `*.py`, so `yonk setup`
    // (and the bench) does not keep the union line: Yonk merges `s.py`.
    sb.apply(
        &[
            (
                ".gitattributes",
                Some(b"*.py merge=union\nzz.py merge=text\n"),
            ),
            ("s.py", Some(b"def f():\n    return 1\n")),
        ],
        "base",
    );
    sb.git(&["checkout", "-q", "-b", "side"]);
    sb.apply(&[("s.py", Some(b"def f():\n    return 3\n"))], "theirs");
    sb.git(&["checkout", "-q", "main"]);
    sb.apply(&[("s.py", Some(b"def f():\n    return 2\n"))], "ours");
    sb.date += 60;
    // Union: plain git merges it cleanly.
    sb.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
    let commit = sb.git(&["rev-parse", "HEAD"]);

    let v = sb.bench_json();
    let m = v["merges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["commit"] == commit.as_str())
        .unwrap_or_else(|| panic!("merge replayed: {v:#}"));
    let files = m["why"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{m:#}");
    assert_eq!(files[0]["path"], "s.py");
    assert_eq!(files[0]["reason"], "overridden_attribute", "{m:#}");
    assert_eq!(files[0]["detail"], "merge=union", "{m:#}");
    assert_eq!(v["why"]["counts"]["overridden_attribute"], 1);

    let text = sb.bench_text();
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("overridden_attribute"))
        .unwrap_or_else(|| panic!("overridden_attribute row in {text}"));
    assert!(line.trim_end().ends_with(" 1"), "{line}");
}

/// Bead yonk-rlhs: a file Yonk's lines name, but whose kept repo driver
/// (`merge=<custom>`) still merges it in the Yonk run, is `repo_attribute`
/// with the repo's setting, not `unsupported_file`: Yonk never ran on it.
#[test]
fn kept_repo_driver_is_its_own_reason() {
    let mut sb = Sandbox::new("repo-driver");
    if !git_has_attr_source(&sb) {
        eprintln!("skipped: git older than 2.42 skips such merges in the replay");
        return;
    }
    sb.apply(
        &[
            // A driver no config defines: git merges the file as text.
            (".gitattributes", Some(b"k.py merge=custom\n")),
            ("k.py", Some(b"def f():\n    return 1\n")),
        ],
        "base",
    );
    let commit = sb.conflict(
        "driver",
        &[("k.py", Some(b"def f():\n    return 2\n"))],
        &[("k.py", Some(b"def f():\n    return 3\n"))],
    );

    let v = sb.bench_json();
    let m = v["merges"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["commit"] == commit.as_str())
        .unwrap_or_else(|| panic!("merge replayed: {v:#}"));
    let files = m["why"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{m:#}");
    assert_eq!(files[0]["path"], "k.py");
    assert_eq!(files[0]["reason"], "repo_attribute", "{m:#}");
    assert_eq!(files[0]["detail"], "merge=custom", "{m:#}");
    assert_eq!(v["why"]["counts"]["repo_attribute"], 1);
    assert_eq!(v["why"]["counts"]["unsupported_file"], 0);
}

#[test]
fn ipython_repeated_imports_resolve_only_the_safe_file() {
    // Trimmed 79c9bc8 plus a control with incompatible edits to the same assertion.
    let mut sb = Sandbox::new("ipython");
    let safe = "test_magic.py";
    let clash = "clash.py";
    let base = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/base.py");
    let ours = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/ours.py");
    let theirs = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/theirs.py");
    let expected =
        include_bytes!("../../../tests/fixtures/py_imports_repeated_from_key/expected.py");
    let commit_pair = |sb: &mut Sandbox, text: &str, assertion: &str, msg: &str| {
        let changed = text.replace("assert actual == expected", assertion);
        sb.apply(
            &[
                (safe, Some(text.as_bytes())),
                (clash, Some(changed.as_bytes())),
            ],
            msg,
        );
    };
    commit_pair(&mut sb, base, "assert actual == expected", "base");
    sb.git(&["checkout", "-q", "-b", "side"]);
    commit_pair(&mut sb, theirs, "assert actual == []", "theirs");
    sb.git(&["checkout", "-q", "main"]);
    commit_pair(&mut sb, ours, "assert actual == [1]", "ours");
    let out = sb.git_out(&["merge", "--no-edit", "side"]);
    assert_eq!(out.status.code(), Some(1));
    sb.apply(
        &[(safe, Some(expected)), (clash, Some(expected))],
        "resolve",
    );

    let report = sb.bench_json();
    let replay = &report["merges"][0];
    assert_eq!(
        replay["removed_vs_human"],
        serde_json::json!([{"path": safe, "matches_human": true}])
    );
    assert_eq!(report["why"]["files"], 1);
    assert_eq!(replay["why"][0]["path"], clash);
}
