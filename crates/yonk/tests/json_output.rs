//! `--json` on merge, claim, who and stats (and the envelope on every other
//! `--json` command): run the built binary in a temp git
//! repo and check each document's schema name, `schema_version` and key set
//! (the exact field snapshots live in `src/json_out.rs`). No network.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let st = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .expect("git is installed");
        assert!(st.success(), "git init failed");
        Repo(dir)
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("YONK_AGENT")
            .env_remove("YONK_STATS")
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env(
                "GIT_CEILING_DIRECTORIES",
                self.0.parent().unwrap_or(&self.0),
            )
            .output()
            .expect("run yonk")
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Parse stdout as exactly one JSON document on one line, and check its
/// schema name, version and keys.
fn doc(o: &Output, schema: &str, keys: &[&str]) -> Value {
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(out.lines().count(), 1, "one line of JSON: {out:?}");
    let v: Value = serde_json::from_str(&out).expect("stdout is JSON");
    assert_eq!(v["schema"], schema, "{v}");
    assert_eq!(v["schema_version"], 1, "{v}");
    let got: BTreeSet<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    let mut want: BTreeSet<&str> = keys.iter().copied().collect();
    want.extend(["schema", "schema_version"]);
    assert_eq!(got, want, "{v}");
    v
}

const MERGE_KEYS: &[&str] = &[
    "path",
    "output",
    "language",
    "strategy",
    "fallback_reason",
    "clean",
    "conflicts",
    "git_text_taken",
    "findings",
    "checks_not_run",
    "dry_run",
];
const CLAIM_KEYS: &[&str] = &[
    "action",
    "agent",
    "branch",
    "targets",
    "claimed",
    "released",
    "conflicts",
    "dry_run",
];
const CLAIM_ENTRY_KEYS: &[&str] = &[
    "agent",
    "branch",
    "path",
    "symbol",
    "intent",
    "created_at",
    "ttl_secs",
    "expires_at",
];

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

#[test]
fn merge_json_reports_entity_merge_and_findings() {
    let repo = Repo::new("merge");
    let base =
        "def a():\n    x = 1\n    y = 2\n    z = 3\n    return x\n\n\ndef b():\n    return 2\n";
    // Both sides edit `a` in different lines (clean, but a both-edited
    // finding); theirs also edits `b`.
    let ours =
        "def a():\n    x = 10\n    y = 2\n    z = 3\n    return x\n\n\ndef b():\n    return 2\n";
    let theirs =
        "def a():\n    x = 1\n    y = 2\n    z = 30\n    return x\n\n\ndef b():\n    return 20\n";
    repo.write("base.py", base);
    repo.write("ours.py", ours);
    repo.write("theirs.py", theirs);
    let o = repo.yonk(&[
        "merge",
        "--json",
        "-o",
        "out.py",
        "base.py",
        "ours.py",
        "theirs.py",
        "src/m.py",
    ]);
    assert_eq!(
        code(&o),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v = doc(&o, "yonk/merge", MERGE_KEYS);
    assert_eq!(v["clean"], true);
    assert_eq!(v["conflicts"], 0);
    assert_eq!(v["language"], "python");
    assert_eq!(v["path"], "src/m.py");
    assert_eq!(v["output"], "out.py");
    assert_eq!(v["fallback_reason"], Value::Null);
    let strategy = v["strategy"].as_str().unwrap();
    assert!(["entity", "git-identical"].contains(&strategy), "{v}");
    let findings = v["findings"].as_array().unwrap();
    assert!(
        findings
            .iter()
            .any(|f| f["kind"] == "both-edited" && f["path"] == "src/m.py"),
        "{v}"
    );
    let merged = std::fs::read_to_string(repo.path().join("out.py")).unwrap();
    assert!(
        merged.contains("x = 10") && merged.contains("z = 30"),
        "{merged}"
    );
    assert!(merged.contains("return 20"), "{merged}");
}

/// Git and Yonk both merge this `action.yml` cleanly, with the new key in
/// another place: git's text is the result, and both documents count it.
#[test]
fn merge_and_stats_json_count_gits_text_taken() {
    let repo = Repo::new("merge-git-text");
    let base = "name: x\ninputs:\n  a:\n    default: 1\n\n  # Second part\n  b:\n    default: 2\n";
    let ours = base.replace("  b:\n", "  m:\n    default: 8\n  b:\n");
    let theirs = base.replace("default: 1\n", "default: 1\n  n:\n    default: 9\n");
    repo.write("base", base);
    repo.write("ours", &ours);
    repo.write("theirs", &theirs);
    let args = ["merge", "--json", "-o", "out", "base", "ours", "theirs"];
    let v = doc(
        &repo.yonk(&[&args[..], &["action.yml"]].concat()),
        "yonk/merge",
        MERGE_KEYS,
    );
    assert_eq!(v["git_text_taken"], true, "{v}");
    assert_eq!(v["clean"], true);
    assert_eq!(v["strategy"], "git-identical");
    let merged = std::fs::read_to_string(repo.path().join("out")).unwrap();
    assert!(merged.contains("default: 1\n  n:\n"), "{merged}");
    // A merge without a parser is git's anyway: not counted.
    let v = doc(
        &repo.yonk(&[&args[..], &["notes"]].concat()),
        "yonk/merge",
        MERGE_KEYS,
    );
    assert_eq!(v["git_text_taken"], false, "{v}");
    let v: Value = serde_json::from_slice(&repo.yonk(&["stats", "--json"]).stdout).unwrap();
    assert_eq!(v["merges"], 2, "{v}");
    assert_eq!(v["git_text_taken"], 1, "{v}");
}

#[test]
fn merge_json_reports_line_fallback_conflict() {
    let repo = Repo::new("merge-conflict");
    repo.write("base", "a\nb\nc\n");
    repo.write("ours", "x\nb\nc\n");
    repo.write("theirs", "y\nb\nc\n");
    let o = repo.yonk(&["merge", "--json", "base", "ours", "theirs", "notes.txt"]);
    assert_eq!(code(&o), 1);
    let v = doc(&o, "yonk/merge", MERGE_KEYS);
    assert_eq!(v["clean"], false);
    assert_eq!(v["conflicts"], 1);
    assert_eq!(v["strategy"], "line");
    assert_eq!(v["fallback_reason"], "unsupported-language");
    assert_eq!(v["language"], "other");
    assert_eq!(v["findings"], serde_json::json!([]));
    // The result still went to OURS, as without --json.
    let merged = std::fs::read_to_string(repo.path().join("ours")).unwrap();
    assert!(merged.contains("<<<<<<<"), "{merged}");
}

#[test]
fn merge_without_json_prints_nothing() {
    let repo = Repo::new("merge-quiet");
    repo.write("base", "a\n");
    repo.write("ours", "b\n");
    repo.write("theirs", "a\n");
    let o = repo.yonk(&["merge", "base", "ours", "theirs", "f.txt"]);
    assert_eq!(code(&o), 0);
    assert!(o.stdout.is_empty());
}

#[test]
fn claim_release_and_who_json() {
    let repo = Repo::new("claims");

    let o = repo.yonk(&["claim", "--json", "--agent", "alice", "src/a.ts::foo"]);
    assert_eq!(
        code(&o),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v = doc(&o, "yonk/claim", CLAIM_KEYS);
    assert_eq!(v["action"], "claim");
    assert_eq!(v["agent"], "alice");
    assert_eq!(v["claimed"], true);
    assert_eq!(v["targets"], serde_json::json!(["src/a.ts::foo"]));
    assert_eq!(v["conflicts"], serde_json::json!([]));

    // Overlap: exit code 4 as in text mode, conflicts listed, nothing on stderr.
    let o = repo.yonk(&["claim", "--json", "--agent", "bob", "src/a.ts"]);
    assert_eq!(code(&o), 4);
    assert!(
        o.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v = doc(&o, "yonk/claim", CLAIM_KEYS);
    assert_eq!(v["claimed"], false);
    let conflicts = v["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["agent"], "alice");
    assert_eq!(conflicts[0]["symbol"], "foo");

    let o = repo.yonk(&["who", "--json"]);
    assert_eq!(code(&o), 0);
    let v = doc(&o, "yonk/who", &["claims"]);
    let claims = v["claims"].as_array().unwrap();
    assert_eq!(claims.len(), 1);
    let entry = &claims[0];
    let keys: BTreeSet<&str> = entry
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, CLAIM_ENTRY_KEYS.iter().copied().collect());
    assert_eq!(
        entry["expires_at"].as_u64().unwrap(),
        entry["created_at"].as_u64().unwrap() + entry["ttl_secs"].as_u64().unwrap()
    );

    let o = repo.yonk(&["claim", "--json", "--agent", "alice", "--release"]);
    assert_eq!(code(&o), 0);
    let v = doc(&o, "yonk/claim", CLAIM_KEYS);
    assert_eq!(v["action"], "release");
    assert_eq!(v["released"], 1);

    let o = repo.yonk(&["who", "--json"]);
    let v = doc(&o, "yonk/who", &["claims"]);
    assert_eq!(v["claims"], serde_json::json!([]));
}

#[test]
fn stats_json() {
    let repo = Repo::new("stats");
    let o = repo.yonk(&["stats", "--json"]);
    assert_eq!(
        code(&o),
        0,
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let v = doc(
        &o,
        "yonk/stats",
        &[
            "merges",
            "clean",
            "conflicted",
            "merges_saved",
            "conflicts_avoided",
            "conflicts_left",
            "skipped_lines",
            "breaks_caught",
            "clean_merges_refused",
            "git_text_taken",
            "views",
            "view_bytes",
            "view_git_bytes",
            "tokens_saved",
            "by_language",
            "by_strategy",
        ],
    );
    assert_eq!(v["merges"], 0);
    assert_eq!(v["by_language"], serde_json::json!({}));
}

/// The commands outside `json_out`'s builders (bead yonk-4x6b) carry the same
/// envelope, first in the document, and keep every key they printed before
/// it (including the older `version`), so readers of those keys still work.
/// `tests/json_schemas.rs` validates all of them against their schemas.
#[test]
fn other_commands_carry_the_envelope() {
    let repo = Repo::new("envelope");
    repo.write(
        "a.py",
        "def f(x):\n    return x\n\n\ndef g():\n    return f(1)\n",
    );
    let git = |args: &[&str]| {
        let st = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(repo.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .expect("git runs");
        assert!(st.success(), "git {args:?}");
    };
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "init"]);

    // (schema, args, keys the document had before the envelope)
    type Case<'a> = (&'a str, &'a [&'a str], &'a [&'a str]);
    let cases: &[Case] = &[
        ("outline", &["outline", "--json", "a.py"], &["files"]),
        (
            "show",
            &["show", "--json", "a.py::f"],
            &["path", "name", "kind", "start", "end", "text"],
        ),
        (
            "find",
            &["find", "--json", "f"],
            &["matches", "total", "omitted"],
        ),
        (
            "status",
            &["status", "--json"],
            &["version", "branch", "head", "clean", "files"],
        ),
        (
            "radar",
            &["radar", "--json", "a.py"],
            &[
                "version", "path", "symbol", "clear", "checked", "hits", "warnings",
            ],
        ),
        (
            "blame",
            &["blame", "--json", "a.py::f"],
            &["version", "path", "entity", "commits"],
        ),
        (
            "policy-check",
            &["policy", "check", "--json", "--base", "HEAD"],
            &["policy", "note", "verdict", "violations"],
        ),
        (
            "context",
            &["context", "--json", "a.py::f"],
            &["path", "name", "kind", "start", "end", "source", "callers"],
        ),
        (
            "edit-replace",
            &[
                "edit",
                "replace",
                "--json",
                "--dry-run",
                "--text",
                "def f(x):\n    return x + 1\n",
                "a.py::f",
            ],
            &["path", "op", "name", "kind", "before", "written", "text"],
        ),
        (
            "dupes",
            &["dupes", "--json", "--all"],
            &["version", "threshold", "min_tokens", "checked", "warnings"],
        ),
        ("audit", &["audit", "--json"], &["records"]),
        (
            "audit-verify",
            &["audit", "verify", "--json"],
            &["ok", "log", "records", "head"],
        ),
        (
            "check",
            &["check", "--json", "--base", "HEAD", "--head", "HEAD"],
            &["findings", "conflicts", "files", "clear"],
        ),
    ];
    for (schema, args, keys) in cases {
        let o = repo.yonk(args);
        let out = String::from_utf8_lossy(&o.stdout);
        let v: Value = serde_json::from_str(&out).unwrap_or_else(|e| {
            panic!(
                "{args:?}: {e}: {out}\n{}",
                String::from_utf8_lossy(&o.stderr)
            )
        });
        assert_eq!(v["schema"], format!("yonk/{schema}"), "{args:?}: {v}");
        assert_eq!(v["schema_version"], 1, "{args:?}: {v}");
        let map = v.as_object().unwrap();
        for k in *keys {
            assert!(map.contains_key(*k), "{args:?}: lost `{k}`: {v}");
        }
        if map.contains_key("version") {
            assert_eq!(v["version"], v["schema_version"], "{args:?}");
        }
        let first: Vec<&str> = map.keys().take(2).map(String::as_str).collect();
        assert_eq!(
            first,
            ["schema", "schema_version"],
            "{args:?}: envelope first"
        );
    }
}
