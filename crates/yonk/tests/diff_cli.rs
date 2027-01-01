//! `yonk diff` (bead yonk-5ns.2): run the built binary in temp repos. Local
//! git only.
//!
//! Fixtures in `tests/fixtures/diff/`: `old.<ext>`/`new.<ext>` for
//! TypeScript, Python and Go (add, delete, modify, rename, signature
//! change), and `recorded-{old,new}.rs.txt`, a real change from this repo's
//! history (`crates/yonk/src/blame.rs` in commit a852eed) for the token test.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn fixture(name: &str) -> String {
    let p = test_support::manifest_dir()
        .join("tests/fixtures/diff")
        .join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-diff-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_AGENT")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(["-c", "commit.gpgsign=false"])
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
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn run(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(["--output-mode", "agent"])
            .args(args)
            .output()
            .unwrap()
    }

    fn yonk(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.insert(1, "--json");
        serde_json::from_str(self.yonk(&a).trim()).unwrap()
    }
}

/// A repo whose `HEAD~1..HEAD` changes the three language fixtures and a
/// text file.
fn fixture_repo(name: &str) -> Repo {
    let r = Repo::new(name);
    for ext in ["ts", "py", "go"] {
        r.write(&format!("src/a.{ext}"), &fixture(&format!("old.{ext}")));
    }
    r.write("notes.txt", "one\n");
    r.commit("base");
    for ext in ["ts", "py", "go"] {
        r.write(&format!("src/a.{ext}"), &fixture(&format!("new.{ext}")));
    }
    r.write("notes.txt", "one\ntwo\n");
    r.commit("change");
    r
}

/// `(change, name, from, signature)` of a file's entities in `yonk/diff`.
fn entities(doc: &Value, path: &str) -> Vec<(String, String, Option<String>, bool)> {
    let file = doc["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("no {path} in {doc}"));
    let mut out: Vec<_> = file["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["change"].as_str().unwrap().to_string(),
                e["name"].as_str().unwrap().to_string(),
                e["from"].as_str().map(str::to_string),
                e["signature"].as_bool().unwrap(),
            )
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

#[test]
fn ts_python_go_fixtures_add_delete_modify_rename_signature() {
    let r = fixture_repo("langs");
    let doc = r.json(&["diff", "HEAD~1..HEAD"]);
    assert_eq!(doc["schema"], "yonk/diff");
    assert_eq!(doc["range"], "HEAD~1..HEAD");
    let cases = [
        (
            "src/a.ts",
            ["body", "gone", "newName", "oldName", "sig", "fresh"],
        ),
        (
            "src/a.py",
            ["body", "gone", "new_name", "old_name", "sig", "fresh"],
        ),
        (
            "src/a.go",
            ["Body", "Gone", "NewName", "OldName", "Sig", "Fresh"],
        ),
    ];
    for (path, [body, gone, new_name, old_name, sig, fresh]) in cases {
        let e = |c: &str, n: &str, f: Option<&str>, s: bool| {
            (c.to_string(), n.to_string(), f.map(str::to_string), s)
        };
        let mut want = vec![
            e("modified", body, None, false),
            e("deleted", gone, None, false),
            e("renamed", new_name, Some(old_name), false),
            e("modified", sig, None, true),
            e("added", fresh, None, false),
        ];
        want.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(entities(&doc, path), want, "{path}");
    }

    // The text list says the same in one line per entity.
    let text = r.yonk(&["diff", "HEAD~1..HEAD", "--", "src/a.py"]);
    assert_eq!(
        text,
        "M src/a.py +7 -7\n  ~ fn body +1 -1\n  - fn gone -2\n  > fn new_name <- old_name +1 -1\n  \
         ~ fn sig +1 -1 signature\n  + fn fresh +2\n  * between entities +2 -2\n"
    );
}

#[test]
fn unsupported_files_get_one_line_pointing_at_git_diff() {
    let r = fixture_repo("unsupported");
    let text = r.yonk(&["diff", "HEAD~1..HEAD", "--", "notes.txt"]);
    assert_eq!(
        text,
        "M notes.txt +1 (unsupported language: git diff -- notes.txt)\n"
    );
    let doc = r.json(&["diff", "HEAD~1..HEAD", "--", "notes.txt"]);
    assert_eq!(doc["files"][0]["fallback"], "unsupported language");
    assert_eq!(doc["files"][0]["entities"], serde_json::json!([]));
}

#[test]
fn worktree_index_and_staged_sides() {
    let r = Repo::new("sides");
    r.write(
        "a.py",
        "def f():\n    return 1\n\n\ndef g():\n    return 2\n",
    );
    r.commit("base");
    r.write(
        "a.py",
        "def f():\n    return 10\n\n\ndef g():\n    return 2\n",
    );
    r.git(&["add", "a.py"]);
    r.write(
        "a.py",
        "def f():\n    return 10\n\n\ndef g():\n    return 20\n",
    );
    // Default: index vs worktree (only g); --staged: HEAD vs index (only f);
    // HEAD: HEAD vs worktree (both).
    assert_eq!(r.yonk(&["diff"]), "M a.py +1 -1\n  ~ fn g +1 -1\n");
    assert_eq!(
        r.yonk(&["diff", "--staged"]),
        "M a.py +1 -1\n  ~ fn f +1 -1\n"
    );
    assert_eq!(
        r.yonk(&["diff", "HEAD"]),
        "M a.py +2 -2\n  ~ fn f +1 -1\n  ~ fn g +1 -1\n"
    );
    r.git(&["add", "a.py"]);
    assert_eq!(r.yonk(&["diff"]), "no changes\n");
    // A new file, staged.
    r.write("b.go", "package b\n\nfunc New() int {\n\treturn 1\n}\n");
    r.git(&["add", "b.go"]);
    let doc = r.json(&["diff", "--cached", "--", "b.go"]);
    assert_eq!(doc["files"][0]["status"], "added");
    assert_eq!(entities(&doc, "b.go")[0].0, "added");
    // Bad input is an error, not a panic.
    let out = r.run(&["diff", "--staged", "HEAD~1..HEAD"]);
    assert!(!out.status.success());
}

#[test]
fn entity_opens_old_and_new_text() {
    let r = fixture_repo("entity");
    let text = r.yonk(&["diff", "HEAD~1..HEAD", "--entity", "src/a.go::Sig"]);
    assert_eq!(
        text,
        "# src/a.go::Sig modified fn +1 -1 signature\n## old 20-22\nfunc Sig(a int) int {\n\treturn a - 1\n}\n\
         ## new 16-18\nfunc Sig(a int, b int) int {\n\treturn a - 1\n}\n"
    );
    // A renamed entity opens by either name; a deleted one shows its old text.
    let by_old = r.yonk(&["diff", "HEAD~1..HEAD", "--entity", "src/a.ts::oldName"]);
    assert!(
        by_old.starts_with("# src/a.ts::newName renamed fn <- oldName"),
        "{by_old}"
    );
    let gone = r.yonk(&["diff", "HEAD~1..HEAD", "--entity", "src/a.py::gone"]);
    assert!(
        gone.contains("## old 9-10\ndef gone():") && !gone.contains("## new"),
        "{gone}"
    );

    let doc = r.json(&["diff", "HEAD~1..HEAD", "--entity", "src/a.py::fresh"]);
    assert_eq!(doc["entity"]["old_text"], Value::Null);
    assert_eq!(
        doc["entity"]["new_text"],
        "def fresh():\n    return \"hi\"\n"
    );
    assert_eq!(doc["files"][0]["entities"].as_array().unwrap().len(), 1);

    // Unchanged or unknown entities, and unchanged files, exit 1.
    for target in [
        "src/a.py::keep",
        "src/a.py::nope",
        "notes.txt::x",
        "other.py::f",
    ] {
        let out = r.run(&["diff", "HEAD~1..HEAD", "--entity", target]);
        assert_eq!(out.status.code(), Some(1), "{target}");
    }
}

#[test]
fn long_entity_opens_as_tight_hunks() {
    let r = Repo::new("long");
    let body: String = (0..80).map(|i| format!("    x{i} = {i}\n")).collect();
    let old = format!("def big():\n{body}    return 0\n");
    r.write("a.py", &old);
    r.commit("base");
    r.write("a.py", &old.replace("x40 = 40", "x40 = 41"));
    let text = r.yonk(&["diff", "--entity", "a.py::big"]);
    assert_eq!(
        text,
        "# a.py::big modified fn +1 -1\n## old 1-82 new 1-82 (hunks; --full for the whole text)\n\
         @@ -39,7 +39,7 @@\n     x37 = 37\n     x38 = 38\n     x39 = 39\n-    x40 = 40\n+    x40 = 41\n     x41 = 41\n     x42 = 42\n     x43 = 43\n"
    );
    let full = r.yonk(&["diff", "--entity", "a.py::big", "--full"]);
    assert!(full.contains("## old 1-82\n") && full.contains("## new 1-82\n"));
    let doc = r.json(&["diff", "--entity", "a.py::big"]);
    assert_eq!(doc["entity"]["new_text"], Value::Null);
    assert!(doc["entity"]["hunks"]
        .as_str()
        .unwrap()
        .starts_with("@@ -39,7"));
}

/// Acceptance: on a recorded real change, the entity list costs at least
/// 90% fewer tokens than `git diff` (tokens estimated as bytes / 4, the
/// budget's rule).
#[test]
fn entity_list_is_90_percent_smaller_than_git_diff() {
    let r = Repo::new("tokens");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-old.rs.txt"));
    r.commit("before");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-new.rs.txt"));
    r.commit("after");
    let git = r.git(&["diff", "HEAD~1..HEAD"]);
    let yonk = r.yonk(&["diff", "HEAD~1..HEAD"]);
    let tokens = |s: &str| s.len().div_ceil(4);
    let (g, y) = (tokens(&git), tokens(&yonk));
    assert!(g > 1000, "the recorded diff is substantial: {g} tokens");
    assert!(
        y * 10 <= g,
        "yonk diff: {y} tokens, git diff: {g} tokens (want >= 90% smaller)\n{yonk}"
    );
    // And it names what changed.
    for name in [
        "fn blame",
        "fn touch_since",
        "fn merge_touch",
        "fn parse_record",
    ] {
        assert!(yonk.contains(name), "{name} missing:\n{yonk}");
    }
}

/// The tokens-saved meter (bead yonk-5ns.9): an agent-mode `yonk diff`
/// appends a view line to `stats.jsonl` with the bytes it printed and an
/// estimate of `git diff`'s bytes close to the real thing; `yonk stats`
/// then shows tokens saved. Human output records nothing.
#[test]
fn agent_views_record_tokens_saved() {
    let r = Repo::new("meter");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-old.rs.txt"));
    r.commit("before");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-new.rs.txt"));
    r.commit("after");
    let stats_file = r.0.join(".git/yonk/stats.jsonl");
    let human = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .args(["--output-mode", "human", "diff", "HEAD~1..HEAD"])
        .output()
        .unwrap();
    assert!(human.status.success());
    assert!(!stats_file.exists(), "human output must not record a view");

    let git = r.git(&["diff", "HEAD~1..HEAD"]);
    let out = r.yonk(&["diff", "HEAD~1..HEAD"]);
    let text = std::fs::read_to_string(&stats_file).expect("view recorded");
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 1, "{text}");
    let v = &lines[0];
    assert_eq!(v["view"], "diff");
    assert_eq!(v["bytes"].as_u64(), Some(out.len() as u64));
    let est = v["git_bytes"].as_u64().unwrap() as f64;
    let real = git.len() as f64;
    assert!(
        (est - real).abs() <= real * 0.25,
        "estimated {est} bytes for git diff, real {real}"
    );

    // Opening one entity is a view too.
    r.yonk(&[
        "diff",
        "HEAD~1..HEAD",
        "--entity",
        "crates/yonk/src/blame.rs::blame",
    ]);
    let stats = r.json(&["stats"]);
    assert_eq!(stats["views"], 2, "{stats}");
    assert!(stats["tokens_saved"].as_u64().unwrap() > 1000, "{stats}");
    let shown = r.yonk(&["stats"]);
    assert!(shown.contains("tokens saved:       ~"), "{shown}");

    // YONK_STATS=0 turns the meter off with the merge stats.
    let before = std::fs::read_to_string(&stats_file).unwrap();
    let off = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .env("YONK_STATS", "0")
        .args(["--output-mode", "agent", "diff", "HEAD~1..HEAD"])
        .output()
        .unwrap();
    assert!(off.status.success());
    assert_eq!(std::fs::read_to_string(&stats_file).unwrap(), before);
}

/// Under `--budget` the meter records the bytes of the page printed, not
/// the paging child's whole output (bead yonk-kivm), with the same git
/// estimate as the unpaged view; one view per page, none in the child.
#[test]
fn budgeted_view_records_the_page_printed() {
    let r = Repo::new("meter-budget");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-old.rs.txt"));
    r.commit("before");
    r.write("crates/yonk/src/blame.rs", &fixture("recorded-new.rs.txt"));
    r.commit("after");
    let stats_file = r.0.join(".git/yonk/stats.jsonl");
    let views = || -> Vec<Value> {
        std::fs::read_to_string(&stats_file)
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };

    let full = r.yonk(&["diff", "HEAD~1..HEAD"]);
    let page = r.yonk(&["diff", "HEAD~1..HEAD", "--budget", "5"]);
    assert!(page.contains("... truncated, "), "{page}");
    assert!(page.len() < full.len(), "page {page:?} vs full {full:?}");
    let v = views();
    assert_eq!(v.len(), 2, "{v:?}");
    assert_eq!(v[1]["view"], "diff");
    assert_eq!(v[1]["bytes"].as_u64(), Some(page.len() as u64));
    assert_eq!(v[1]["git_bytes"], v[0]["git_bytes"]);

    // Following the cursor records the next page's bytes the same way, but
    // no git estimate: the first page counted it for the whole command
    // (bead yonk-2tqw), so paging never claims more saved than one view.
    let cursor = page
        .lines()
        .last()
        .and_then(|l| l.rsplit("--cursor ").next())
        .unwrap()
        .trim()
        .to_owned();
    let next = r.yonk(&["diff", "HEAD~1..HEAD", "--cursor", &cursor]);
    let v = views();
    assert_eq!(v.len(), 3, "{v:?}");
    assert_eq!(v[2]["bytes"].as_u64(), Some(next.len() as u64));
    assert_eq!(v[2]["git_bytes"].as_u64(), Some(0), "{v:?}");
    // A fresh first page counts git again, like any new command.
    let again = r.yonk(&["diff", "HEAD~1..HEAD", "--budget", "5"]);
    assert_eq!(again, page);
    let v = views();
    assert_eq!(v.len(), 4, "{v:?}");
    assert_eq!(v[3]["git_bytes"], v[0]["git_bytes"]);

    // Human output records nothing, paged or not.
    let human = r
        .cmd(env!("CARGO_BIN_EXE_yonk"))
        .args([
            "--output-mode",
            "human",
            "diff",
            "HEAD~1..HEAD",
            "--budget",
            "5",
        ])
        .output()
        .unwrap();
    assert!(human.status.success());
    assert_eq!(views().len(), 4);
}

/// `--entity` takes a member as the source spells it, with or without its type.
#[test]
fn entity_opens_a_quoted_member() {
    let r = Repo::new("quoted");
    let old = "class C {\n  'k'() { return 1; }\n  \"a.b\"() { return 1; }\n  [A.b]() { return 1; }\n}\n";
    r.write("a.ts", old);
    r.commit("base");
    r.write("a.ts", &old.replace('1', "2"));
    for (names, want) in [
        (["C.k", "C.'k'", "C[\"k\"]", "k", "'k'", "\"k\""], "C.k"),
        (
            ["C.'a.b'", "C.\"a.b\"", "C['a.b']", "'a.b'", "\"a.b\"", "['a.b']"],
            "C.'a.b'",
        ),
        (
            ["C.[A.b]", "C.[ A.b ]", "C.[A['b']]", "[A.b]", "[ A.b ]", "[A['b']]"],
            "C.[A.b]",
        ),
    ] {
        for name in names {
            let text = r.yonk(&["diff", "--entity", &format!("a.ts::{name}")]);
            let head = format!("# a.ts::{want} modified");
            assert!(text.starts_with(&head), "{name}: {text}");
        }
    }
    let out = r.run(&["diff", "--entity", "a.ts::'a'"]);
    assert_eq!(out.status.code(), Some(1));
}
