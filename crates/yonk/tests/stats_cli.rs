//! `yonk stats` and the merge driver's stats recording, run against the built
//! binary in a temp git repo. No network: only local `git init`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Repo(PathBuf);

impl Repo {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-stats-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_STATS")
            .output()
            .unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn stats_file(&self) -> PathBuf {
        self.0.join(".git").join("yonk").join("stats.jsonl")
    }

    /// Run the merge driver on a fresh copy of `c` (OURS is overwritten).
    fn merge(&self, c: &Case) -> (i32, String) {
        let ours = format!("ours{}", c.ext);
        self.write(&format!("base{}", c.ext), c.base);
        self.write(&ours, c.ours);
        self.write(&format!("theirs{}", c.ext), c.theirs);
        let path = format!("src/file{}", c.ext);
        let out = self.yonk(&[
            "merge",
            &format!("base{}", c.ext),
            &ours,
            &format!("theirs{}", c.ext),
            &path,
        ]);
        (out.status.code().unwrap_or(-1), self.read(&ours))
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

struct Case {
    ext: &'static str,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
}

const BASE_GO: &str = "package main\n\nfunc a() int {\n\treturn 1\n}\n";

/// Both sides append a different function: a line merge conflicts, yonk doesn't.
const ENTITY_WIN: Case = Case {
    ext: ".go",
    base: BASE_GO,
    ours: "package main\n\nfunc a() int {\n\treturn 1\n}\n\nfunc b() int {\n\treturn 2\n}\n",
    theirs: "package main\n\nfunc a() int {\n\treturn 1\n}\n\nfunc c() int {\n\treturn 3\n}\n",
};

/// A real conflict in an unsupported language.
const REAL_CONFLICT: Case = Case {
    ext: ".txt",
    base: "a\nb\nc\n",
    ours: "x\nb\nc\n",
    theirs: "y\nb\nc\n",
};

const CASES: &[&Case] = &[&ENTITY_WIN, &REAL_CONFLICT];

#[test]
fn merges_are_recorded_and_totalled() {
    let repo = Repo::new("record");
    let empty = repo.yonk(&["stats"]);
    assert_eq!(empty.status.code(), Some(0));
    assert!(
        stdout(&empty).contains("merges:             0"),
        "{}",
        stdout(&empty)
    );

    assert_eq!(repo.merge(&ENTITY_WIN).0, 0);
    assert_eq!(repo.merge(&REAL_CONFLICT).0, 1);

    let lines = std::fs::read_to_string(repo.stats_file()).unwrap();
    assert_eq!(lines.lines().count(), 2, "{lines}");
    assert!(lines.contains(r#""language":"go""#), "{lines}");
    assert!(lines.contains(r#""strategy":"entity""#), "{lines}");
    assert!(
        lines.contains(r#""strategy":"line:unsupported-language""#),
        "{lines}"
    );
    // The entity merge carries its entity counts; the line fallback doesn't.
    let recs: Vec<serde_json::Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        recs[0]["entities"],
        serde_json::json!({"total": 3, "ours": 1, "theirs": 1, "both": 0, "conflicted": 0})
    );
    assert_eq!(recs[0]["line_conflicts"], 1);
    assert!(recs[1].get("entities").is_none(), "{lines}");

    let out = stdout(&repo.yonk(&["stats"]));
    assert!(out.contains("merges:             2"), "{out}");
    assert!(out.contains("merges saved:       1"), "{out}");
    assert!(out.contains("conflicts avoided:  1"), "{out}");
    assert!(out.contains("conflicts left:     1"), "{out}");
    assert!(
        out.contains("entity merges:      1 (3 entities, 0 changed on both sides, 0 conflicted)"),
        "{out}"
    );

    let json: serde_json::Value =
        serde_json::from_str(&stdout(&repo.yonk(&["stats", "--json"]))).unwrap();
    assert_eq!(json["merges"], 2);
    assert_eq!(json["conflicts_avoided"], 1);

    let badge = stdout(&repo.yonk(&["stats", "--badge"]));
    assert_eq!(
        badge.trim(),
        "[![yonk: 1 conflict avoided](https://img.shields.io/badge/yonk-1%20conflict%20avoided-brightgreen)](https://github.com/kaiserarg/yonk)"
    );
}

#[test]
fn unwritable_stats_file_does_not_change_the_merge() {
    let normal = Repo::new("normal");
    let blocked = Repo::new("blocked");
    // `.git/yonk` is a file, so `.git/yonk/stats.jsonl` can't be created
    // (this holds even when tests run as root).
    std::fs::write(blocked.0.join(".git").join("yonk"), "").unwrap();
    for c in CASES {
        let want = normal.merge(c);
        let got = blocked.merge(c);
        assert_eq!(got, want, "merge of {} changed", c.ext);
    }
    assert!(normal.stats_file().is_file());
    assert!(!blocked.stats_file().exists());
}

#[test]
fn yonk_stats_env_opts_out() {
    let repo = Repo::new("optout");
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["merge", "b", "o", "t", "x.txt"])
        .current_dir(&repo.0)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env("YONK_STATS", "0")
        .output()
        .map(|o| o.status.code());
    // Files don't exist: the merge errors, and nothing is recorded either way.
    assert_eq!(out.unwrap(), Some(2));
    repo.write("b", "a\n");
    repo.write("o", "a\nb\n");
    repo.write("t", "a\n");
    let st = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(["merge", "b", "o", "t", "x.txt"])
        .current_dir(&repo.0)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env("YONK_STATS", "off")
        .status()
        .unwrap();
    assert!(st.success());
    assert!(!repo.stats_file().exists());
}

#[test]
fn stats_outside_a_repo_fails_cleanly() {
    let dir = std::env::temp_dir().join(format!("yonk-stats-norepo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Only meaningful when no ancestor of the temp dir is a git repo.
    if !Path::new(&dir).ancestors().any(|d| d.join(".git").exists()) {
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("stats")
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The README's badge example must be exactly what `yonk stats --badge`
/// prints (for 42 conflicts avoided), and must show the command.
#[test]
fn readme_badge_snippet_matches_badge_output() {
    let readme =
        std::fs::read_to_string(test_support::manifest_dir().join("../../README.md")).unwrap();
    assert!(
        readme.contains("yonk stats --badge"),
        "README lacks the command"
    );
    let totals = yonk_core::stats::Totals {
        conflicts_avoided: 42,
        ..Default::default()
    };
    let badge = yonk_core::stats::badge_markdown(&totals);
    assert!(
        readme.lines().any(|l| l.trim() == badge),
        "README badge example is out of date; expected a line:\n{badge}"
    );
}

/// `yonk stats --card` writes an SVG from the local file, filtered by
/// `--period` (default week), to stdout or `--output`.
#[test]
fn card_respects_period_and_output() {
    let repo = Repo::new("card");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let rec = |ts: u64, avoided: usize| {
        format!(
            r#"{{"ts":{ts},"outcome":"clean","language":"go","strategy":"entity","conflicts":0,"line_conflicts":{avoided}}}"#
        )
    };
    std::fs::create_dir_all(repo.stats_file().parent().unwrap()).unwrap();
    std::fs::write(
        repo.stats_file(),
        [rec(now - 60, 3), rec(now - 20 * 86_400, 4), rec(1, 5)].join("\n"),
    )
    .unwrap();

    let week = repo.yonk(&["stats", "--card"]);
    assert_eq!(week.status.code(), Some(0));
    let svg = stdout(&week);
    assert!(svg.starts_with("<svg "), "{svg}");
    assert!(svg.contains("3 merge conflicts avoided this week"), "{svg}");

    let month = stdout(&repo.yonk(&["stats", "--card", "--period", "month"]));
    assert!(
        month.contains("7 merge conflicts avoided this month"),
        "{month}"
    );

    let out = repo.yonk(&["stats", "--card", "--period", "all", "-o", "card.svg"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout(&out).is_empty());
    assert!(repo
        .read("card.svg")
        .contains("12 merge conflicts avoided all time"));

    // The text report honours --period too; a bad period is a usage error.
    let text = stdout(&repo.yonk(&["stats", "--period", "week"]));
    assert!(text.contains("conflicts avoided:  3"), "{text}");
    assert_eq!(
        repo.yonk(&["stats", "--period", "year"]).status.code(),
        Some(2)
    );
    assert_eq!(
        repo.yonk(&["stats", "--card", "--badge"]).status.code(),
        Some(2)
    );
    let _ = std::fs::remove_dir_all(&repo.0);
}

/// Ours adds a call to `helper`; theirs deletes `helper`. Git's line merge is
/// clean but calls a function that no longer exists; yonk keeps a conflict.
/// (`describe(suite, ...)` is not keyed, so it folds into `helper`'s unit and
/// the entity merge conflicts, as in core's `run` tests.)
const BREAK_CAUGHT: Case = Case {
    ext: ".js",
    base: "function helper() {\n  return 1;\n}\n\ndescribe(suite, function(){\n  it('a', function(){\n    helper();\n  })\n\n  it('b', function(){\n    other();\n  })\n})\n",
    ours: "function helper() {\n  return 1;\n}\n\ndescribe(suite, function(){\n  it('a', function(){\n    helper();\n  })\n\n  it('b', function(){\n    other();\n  })\n\n  it('c', function(){\n    helper();\n  })\n})\n",
    theirs: "function assist(n) {\n  const factor = compute(n);\n  return factor * 2;\n}\n\ndescribe(suite, function(){\n  it('a', function(){\n    assist();\n  })\n\n  it('b', function(){\n    other();\n  })\n})\n",
};

/// A semantic break the merge driver caught is recorded as `breaks` in
/// `stats.jsonl` and shows up in `yonk stats` and on the card.
#[test]
fn caught_breaks_are_recorded_and_shown() {
    let repo = Repo::new("breaks");
    let (code, merged) = repo.merge(&BREAK_CAUGHT);
    assert_eq!(code, 1, "{merged}");
    assert!(merged.contains("<<<<<<<"), "{merged}");
    assert_eq!(repo.merge(&ENTITY_WIN).0, 0);

    let lines = std::fs::read_to_string(repo.stats_file()).unwrap();
    let recs: Vec<serde_json::Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(recs.len(), 2, "{lines}");
    assert_eq!(recs[0]["breaks"], 1, "{lines}");
    // A merge with nothing caught omits the field.
    assert!(recs[1].get("breaks").is_none(), "{lines}");

    let text = stdout(&repo.yonk(&["stats"]));
    assert!(text.contains("breaks caught:      1"), "{text}");
    let card = stdout(&repo.yonk(&["stats", "--card"]));
    // The third tile ("semantic breaks caught", label wrapped) shows 1.
    assert!(card.contains("semantic breaks"), "{card}");
    let tile = card
        .lines()
        .find(|l| l.starts_with(r#"<text x="520" y="470""#))
        .unwrap_or_default();
    assert!(tile.ends_with(">1</text>"), "{card}");
}

/// Bead yonk-7f1z (nest f0c95c8): ours deletes `const jsonCodec` and its
/// uses, theirs adds a test that reads it (`jsonCodec.encode(...)`). Git
/// merges cleanly into a dangling name; since bead yonk-1a81 the driver
/// conflicts on the deleted definition instead (as it does for a deleted
/// function called bare, yonk-pxp6) and records the break as caught.
#[test]
fn deleted_definition_read_through_a_member_conflicts() {
    let fixture = test_support::manifest_dir()
        .join("../../tests/fixtures/bench_regress_nest_f0c95c8_nats_record_serializer_spec");
    let read = |stem: &str| std::fs::read_to_string(fixture.join(format!("{stem}.ts"))).unwrap();
    let repo = Repo::new("member-read");
    for stem in ["base", "ours", "theirs"] {
        repo.write(&format!("{stem}.ts"), &read(stem));
    }
    let out = repo.yonk(&[
        "merge",
        "base.ts",
        "ours.ts",
        "theirs.ts",
        "packages/microservices/test/serializers/nats-record.serializer.spec.ts",
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    let merged = repo.read("ours.ts");
    let start = merged.find("<<<<<<<").unwrap();
    let end = merged.find(">>>>>>>").unwrap();
    assert!(merged[start..end].contains("const jsonCodec"), "{merged}");
    assert!(merged[end..].contains("jsonCodec.encode"), "{merged}");
    assert!(!stderr.contains("merged cleanly"), "{stderr}");

    let lines = std::fs::read_to_string(repo.stats_file()).unwrap();
    let rec: serde_json::Value = serde_json::from_str(lines.trim()).unwrap();
    assert_eq!(rec["breaks"], 1, "{lines}");
    assert_eq!(rec["conflicts"], 1, "{lines}");
}

/// Bead yonk-7l79: a deleted definition the other side still reads as a
/// plain value (`[foo]`) conflicts on the definition, as a call (yonk-pxp6)
/// or a member read (yonk-1a81) does, and the break is recorded as caught.
#[test]
fn deleted_definition_read_as_a_value_conflicts() {
    let repo = Repo::new("value-read");
    repo.write(
        "base.py",
        "def foo():\n    return 1\n\n\ndef main():\n    return 0\n",
    );
    repo.write("ours.py", "def main():\n    return 0\n");
    repo.write(
        "theirs.py",
        "def foo():\n    return 1\n\n\ndef main():\n    return [foo]\n",
    );
    let out = repo.yonk(&["merge", "base.py", "ours.py", "theirs.py", "src/m.py"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    let merged = repo.read("ours.py");
    let start = merged.find("<<<<<<<").unwrap();
    let end = merged.find(">>>>>>>").unwrap();
    assert!(merged[start..end].contains("def foo():"), "{merged}");
    assert!(merged.contains("[foo]"), "{merged}");

    let lines = std::fs::read_to_string(repo.stats_file()).unwrap();
    let rec: serde_json::Value = serde_json::from_str(lines.trim()).unwrap();
    assert_eq!(rec["breaks"], 1, "{lines}");
    assert_eq!(rec["conflicts"], 1, "{lines}");
}

/// A deleted definition whose new use the merge does not force into a
/// conflict (Go: a function deleted from a file that never used it may have
/// moved to another file of the package) keeps git's clean result: the
/// driver flags the dangling name on stderr, which git shows, and records
/// it as a break caught.
#[test]
fn clean_merge_that_keeps_a_deleted_definitions_use_is_flagged() {
    let repo = Repo::new("flagged");
    let base = "package p\n\nfunc helper() int {\n\treturn 1\n}\n\n\
                func A() int {\n\treturn 2\n}\n\nfunc B() int {\n\treturn 3\n}\n";
    repo.write("base.go", base);
    repo.write(
        "ours.go",
        &base.replace("func helper() int {\n\treturn 1\n}\n\n", ""),
    );
    repo.write(
        "theirs.go",
        &format!("{base}\nfunc C() []func() int {{\n\treturn []func() int{{helper}}\n}}\n"),
    );
    let out = repo.yonk(&["merge", "base.go", "ours.go", "theirs.go", "src/p.go"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(repo.read("ours.go").contains("{helper}"));
    assert!(stderr.contains("src/p.go"), "{stderr}");
    assert!(
        stderr.contains("`helper` was renamed or deleted by ours"),
        "{stderr}"
    );
    assert!(stderr.contains("yonk check"), "{stderr}");

    let lines = std::fs::read_to_string(repo.stats_file()).unwrap();
    let rec: serde_json::Value = serde_json::from_str(lines.trim()).unwrap();
    assert_eq!(rec["breaks"], 1, "{lines}");
    assert_eq!(rec["conflicts"], 0, "{lines}");
}

/// A clean merge with no break says nothing on stderr.
#[test]
fn clean_merge_without_a_break_is_quiet() {
    let repo = Repo::new("quiet");
    let (base, ours, theirs) = ("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n");
    repo.write("base.py", base);
    repo.write("ours.py", ours);
    repo.write("theirs.py", theirs);
    let out = repo.yonk(&["merge", "base.py", "ours.py", "theirs.py", "f.py"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
