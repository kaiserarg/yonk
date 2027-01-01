//! `yonk audit` and `yonk audit verify` against the built binary, on a
//! fixture log written with `yonk_core::audit` into a temp git repo. No network.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};
use test_support::TempDir;

use yonk_core::audit::{AuditLog, CheckRun, CheckStatus, Entry};

struct Repo(TempDir);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = TempDir::new(&format!("audit-cli-{name}"));
        let st = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .status()
            .expect("git is installed");
        assert!(st.success(), "git init failed");
        Repo(dir)
    }

    fn log(&self) -> AuditLog {
        AuditLog::for_git_dir(&self.0.join(".git"))
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap()
    }
}

// 2026-12-01T00:00:00Z
const DEC1: u64 = 1_796_083_200;
const DAY: u64 = 86_400;

/// The fixture log: four records over four days, three agents.
fn fixture(repo: &Repo) {
    let log = repo.log();
    let mut a = Entry::landing("alice", "agent/a1", "main", "c0ffee1", DEC1);
    a.files = vec!["src/payments/charge.ts".into(), "README.md".into()];
    a.checks = vec![CheckRun {
        name: "verify".into(),
        status: CheckStatus::Pass,
        duration_ms: Some(900),
    }];
    a.policies = vec!["require-green".into()];
    log.append(a).unwrap();

    let mut b = Entry::landing("bob", "agent/b1", "main", "beef002", DEC1 + DAY);
    b.files = vec!["src/api/users.go".into()];
    log.append(b).unwrap();

    let mut c = Entry::collision(
        "carol",
        "alice",
        vec!["src/payments/refund.py".into()],
        DEC1 + 2 * DAY,
    );
    c.outcome = "conflict".into();
    log.append(c).unwrap();

    let mut d = Entry::landing("alice", "agent/a2", "main", "c0ffee4", DEC1 + 3 * DAY);
    d.files = vec!["docs/guide.md".into()];
    log.append(d).unwrap();
}

fn json_seqs(out: &Output) -> Vec<u64> {
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    assert_eq!(v["schema"], "yonk/audit");
    assert_eq!(v["schema_version"], 1);
    v["records"]
        .as_array()
        .expect("records array")
        .iter()
        .map(|r| r["seq"].as_u64().unwrap())
        .collect()
}

#[test]
fn filters_return_the_right_records() {
    let repo = Repo::new("filters");
    fixture(&repo);
    let dec3 = (DEC1 + 2 * DAY).to_string();
    let cases: Vec<(Vec<&str>, Vec<u64>)> = vec![
        (vec![], vec![0, 1, 2, 3]),
        // alice acted in 0 and 3, and was the other agent in the collision 2.
        (vec!["--agent", "alice"], vec![0, 2, 3]),
        (vec!["--agent", "bob"], vec![1]),
        (vec!["--agent", "nobody"], vec![]),
        (vec!["--since", "2026-12-03"], vec![2, 3]),
        (vec!["--since", &dec3], vec![2, 3]),
        (vec!["--since", "2026-12-02T00:00:01Z"], vec![2, 3]),
        (
            vec!["--since", "2026-12-02", "--until", "2026-12-04"],
            vec![1, 2],
        ),
        (
            vec!["--agent", "alice", "--since", "2026-12-02"],
            vec![2, 3],
        ),
        (vec!["--path", "src/payments"], vec![0, 2]),
        (vec!["--path", "src/api/users.go"], vec![1]),
        (vec!["--kind", "collision"], vec![2]),
        (vec!["--agent", "alice", "--limit", "1"], vec![3]),
    ];
    for (filters, want) in cases {
        let mut args = vec!["audit", "--json"];
        args.extend(&filters);
        assert_eq!(json_seqs(&repo.yonk(&args)), want, "{filters:?}");
    }
    // A relative age far enough back covers everything.
    assert_eq!(
        json_seqs(&repo.yonk(&["audit", "--json", "--since", "100000w"])),
        vec![0, 1, 2, 3]
    );
}

#[test]
fn text_listing_shows_the_records() {
    let repo = Repo::new("text");
    fixture(&repo);
    let out = repo.yonk(&["audit", "--agent", "bob"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("#1"), "{text}");
    assert!(text.contains("2026-12-02T00:00:00Z"), "{text}");
    assert!(text.contains("agent/b1 -> main"), "{text}");
    assert!(text.contains("src/api/users.go"), "{text}");
    assert!(!text.contains("alice"), "{text}");

    let out = repo.yonk(&["audit", "--agent", "alice", "--kind", "landing"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("verify=pass"), "{text}");
    assert!(text.contains("require-green"), "{text}");

    let out = repo.yonk(&["audit", "--agent", "nobody"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("no audit records match"));
}

#[test]
fn bad_filters_are_errors_not_panics() {
    let repo = Repo::new("bad");
    fixture(&repo);
    for args in [
        &["audit", "--since", "yesterday"][..],
        &["audit", "--since", "2026-13-40"],
        &["audit", "--kind", "explosion"],
    ] {
        let out = repo.yonk(args);
        assert!(!out.status.success(), "{args:?}");
        assert_ne!(out.status.code(), Some(101), "{args:?} panicked");
    }
}

#[test]
fn verify_passes_on_an_intact_log() {
    let repo = Repo::new("intact");
    fixture(&repo);
    let out = repo.yonk(&["audit", "verify"]);
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("OK: 4 record(s)"), "{text}");

    let out = repo.yonk(&["audit", "verify", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], "yonk/audit-verify");
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["ok"], true);
    assert_eq!(v["records"], 4);
    assert_eq!(v["head"].as_str().unwrap().len(), 64);
}

#[test]
fn verify_passes_on_a_missing_log() {
    let repo = Repo::new("missing");
    let out = repo.yonk(&["audit", "verify"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("0 record(s)"));
    let out = repo.yonk(&["audit", "--json"]);
    assert_eq!(json_seqs(&out), Vec::<u64>::new());
}

fn edit_line(path: &Path, idx: usize, f: impl Fn(&str) -> String) {
    let text = std::fs::read_to_string(path).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines[idx] = f(&lines[idx]);
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn verify_fails_naming_the_edited_record() {
    // (what to edit, 0-based line, expected record named)
    type Edit = fn(&str) -> String;
    let cases: [(&str, usize, Edit); 3] = [
        ("agent", 1, |l| l.replace("\"bob\"", "\"mallory\"")),
        ("outcome", 2, |l| l.replace("conflict", "clean")),
        ("time", 3, |l| {
            l.replace(&(DEC1 + 3 * DAY).to_string(), &DEC1.to_string())
        }),
    ];
    for (what, idx, edit) in cases {
        let repo = Repo::new(&format!("edited-{what}"));
        fixture(&repo);
        let log = repo.log();
        edit_line(log.path(), idx, edit);

        let out = repo.yonk(&["audit", "verify"]);
        assert_eq!(out.status.code(), Some(1), "{what}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("TAMPERED"), "{what}: {text}");
        assert!(
            text.contains(&format!("record #{idx} (line {})", idx + 1)),
            "{what}: {text}"
        );

        let out = repo.yonk(&["audit", "verify", "--json"]);
        assert_eq!(out.status.code(), Some(1), "{what}");
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["record"], idx as u64, "{what}");
        assert_eq!(v["line"], idx as u64 + 1, "{what}");

        // Listing a tampered log is an error, never a silently wrong answer.
        let out = repo.yonk(&["audit"]);
        assert!(!out.status.success(), "{what}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("yonk audit verify"));
    }
}

#[test]
fn log_flag_reads_an_explicit_file() {
    let repo = Repo::new("explicit");
    fixture(&repo);
    let path = repo.log().path().to_path_buf();
    let elsewhere = std::env::temp_dir();
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["audit", "--json", "--agent", "carol", "--log"])
        .arg(&path)
        .current_dir(&elsewhere)
        .output()
        .unwrap();
    assert_eq!(json_seqs(&out), vec![2]);
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["audit", "verify", "--log"])
        .arg(&path)
        .current_dir(&elsewhere)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn verify_reports_the_anchor_and_catches_a_full_rewrite() {
    let repo = Repo::new("anchor");
    fixture(&repo);
    let out = repo.yonk(&["audit", "verify", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["anchor"]["ref"], "refs/yonk/audit-head");
    assert_eq!(v["anchor"]["seq"], 3);
    assert_eq!(v["anchor"]["hash"], v["head"]);
    let text = String::from_utf8_lossy(&repo.yonk(&["audit", "verify"]).stdout).into_owned();
    assert!(
        text.contains("anchored in refs/yonk/audit-head at record #3"),
        "{text}"
    );

    // Rewrite the whole file with a fresh, internally valid chain.
    let forged_path = repo.0.join("forged.jsonl");
    let forged = AuditLog::at(forged_path.clone());
    for n in 0..4 {
        forged
            .append(Entry::landing(
                "mallory",
                "agent/m",
                "main",
                "bad",
                DEC1 + n,
            ))
            .unwrap();
    }
    std::fs::copy(&forged_path, repo.log().path()).unwrap();
    // The chain alone would pass: only the anchor catches it.
    let out = repo.yonk(&["audit", "verify", "--log", forged_path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));

    let out = repo.yonk(&["audit", "verify"]);
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("TAMPERED: record #3 (line 4)"), "{text}");
    assert!(text.contains("none of it can be trusted"), "{text}");
    let out = repo.yonk(&["audit", "verify", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(v["record"], 3);
    assert!(v["reason"]
        .as_str()
        .unwrap()
        .contains("refs/yonk/audit-head"));
}

#[test]
fn verify_with_an_explicit_log_is_unanchored() {
    let repo = Repo::new("unanchored");
    fixture(&repo);
    let path = repo.log().path().to_path_buf();
    let out = repo.yonk(&["audit", "verify", "--json", "--log", path.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["anchor"], serde_json::Value::Null);
}

#[test]
fn partial_checks_a_file_that_starts_later() {
    let repo = Repo::new("partial");
    fixture(&repo);
    let text = std::fs::read_to_string(repo.log().path()).unwrap();
    let all: Vec<&str> = text.split_inclusive('\n').collect();
    let part = repo.0.join("part.jsonl");
    let file = part.to_str().unwrap();
    let plain = ["audit", "verify", "--log", file];
    let flagged = ["audit", "verify", "--log", file, "--partial"];
    let json = ["audit", "verify", "--log", file, "--partial", "--json"];
    let run = |args: &[&str]| {
        let out = repo.yonk(args);
        let stdout = String::from_utf8(out.stdout).unwrap();
        (out.status.code(), stdout)
    };
    let parse = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();

    std::fs::write(&part, all[2..].concat()).unwrap();
    let (code, out) = run(&plain);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("--partial"), "{out}");
    let (code, out) = run(&flagged);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("first record #2, last record #3"), "{out}");
    assert!(
        out.contains("not checked: anything before record #2"),
        "{out}"
    );
    let (code, out) = run(&json);
    assert_eq!(code, Some(0), "{out}");
    let v = parse(&out);
    assert_eq!(v["schema"], "yonk/audit-verify");
    assert_eq!((&v["ok"], &v["partial"]), (&true.into(), &true.into()));
    assert_eq!((&v["first"], &v["last"]), (&2.into(), &3.into()));
    assert_eq!(v["earlier_checked"], false);

    // The record number is the log's, not the line's.
    for (name, rows, names) in [
        ("missing", [all[1], all[3]], Some(2)),
        ("reordered", [all[3], all[2]], Some(4)),
        (
            "changed",
            [all[1], &all[2].replace("carol", "mallory")],
            Some(2),
        ),
        (
            "changed first",
            [&all[1].replace("bob", "mallory"), all[2]],
            None,
        ),
    ] {
        std::fs::write(&part, rows.concat()).unwrap();
        let (code, out) = run(&json);
        assert_eq!(code, Some(1), "{name}: {out}");
        let v = parse(&out);
        assert_eq!(v["ok"], false, "{name}");
        assert_eq!(v["record"].as_u64(), names, "{name}: {out}");
        let (code, out) = run(&flagged);
        assert_eq!(code, Some(1), "{name}: {out}");
        assert!(out.contains("TAMPERED"), "{name}: {out}");
    }

    std::fs::write(&part, "").unwrap();
    let (code, out) = run(&flagged);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("0 record(s)"), "{out}");
    let v = parse(&run(&json).1);
    assert_eq!(
        (&v["records"], &v["first"]),
        (&0.into(), &serde_json::Value::Null)
    );

    // A file that is not there is not an empty export.
    std::fs::remove_file(&part).unwrap();
    assert_ne!(run(&flagged).0, Some(0));

    // Only for a file.
    let out = repo.yonk(&["audit", "verify", "--partial"]);
    assert_eq!(out.status.code(), Some(2));
}
