//! `yonk orient` (bead yonk-5ns.4): run the built binary on a fixture repo
//! with a dirty tree, another agent's claim and an open conflict. Local git
//! only.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use std::process::{Command, Output};

use test_support::TempDir;

const TS: &str =
    "export function foo() {\n  return 1;\n}\n\nexport function bar() {\n  return 2;\n}\n";
const PY: &str = "def hello():\n    return 1\n\n\ndef world():\n    return 2\n";

/// Fixed identity and dates, so commit hashes are the same on every run. The
/// ceiling (here and in [`yonk`]) keeps a repo above the temp dir out of it.
fn git_cmd(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z");
    c
}

fn git(dir: &Path, args: &[&str]) -> Output {
    git_cmd(dir).args(args).output().expect("git is installed")
}

/// Exit status, stdout and stderr, for failure messages.
fn describe(out: &Output) -> String {
    format!(
        "{}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn ok(dir: &Path, args: &[&str]) {
    let out = git(dir, args);
    assert!(out.status.success(), "git {args:?}: {}", describe(&out));
}

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn commit(dir: &Path, msg: &str) {
    ok(dir, &["add", "-A"]);
    ok(dir, &["commit", "-q", "-m", msg]);
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_AGENT")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("YONK_AGENT_ID", "agent-1")
        .env("YONK_STATS", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("NO_COLOR", "1")
        .output()
        .expect("run yonk")
}

fn stdout(out: &Output) -> String {
    assert!(out.status.success(), "yonk failed: {}", describe(out));
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// A repo one commit ahead of and one behind its upstream `up`, in the
/// middle of a conflicted merge of `side` (on `hello` in `src/b.py`), with
/// `foo` in `src/a.ts` modified, one untracked file, a conflict packet for
/// `src/b.py` (and a stale one for `notes.txt`), and agent-2's claims on `src/a.ts::foo` (shown) and
/// `other.go` (not changed here, so not shown).
fn fixture(tag: &str) -> TempDir {
    let dir = TempDir::new(tag);
    let d = dir.path();
    ok(d, &["init", "-q", "-b", "main"]);
    write(d, "src/a.ts", TS);
    write(d, "src/b.py", PY);
    write(d, "notes.txt", "hello\n");
    commit(d, "base");
    ok(d, &["branch", "up"]);
    ok(d, &["branch", "side"]);

    ok(d, &["checkout", "-q", "up"]);
    write(d, "notes.txt", "hello upstream\n");
    commit(d, "up: notes");

    ok(d, &["checkout", "-q", "side"]);
    write(d, "src/b.py", &PY.replace("return 1", "return 3"));
    commit(d, "side: hello returns 3");

    ok(d, &["checkout", "-q", "main"]);
    ok(d, &["branch", "-q", "--set-upstream-to=up"]);
    write(d, "src/b.py", &PY.replace("return 1", "return 2"));
    commit(d, "main: hello returns 2");

    let merge = git(d, &["merge", "-q", "--no-edit", "side"]);
    assert!(!merge.status.success(), "the merge must conflict");

    write(d, "src/a.ts", &TS.replace("return 1", "return 10"));
    write(d, "scratch.txt", "notes\n");
    write(d, ".git/yonk/conflicts/src/b.py.json", "{}\n");
    // A stale packet: notes.txt is not conflicted, so it is not listed.
    write(d, ".git/yonk/conflicts/notes.txt.json", "{}\n");

    for target in ["src/a.ts::foo", "other.go"] {
        let out = yonk(d, &["claim", "--agent", "agent-2", target]);
        stdout(&out);
    }
    // agent-1's own claim on a changed file is not "another agent's".
    stdout(&yonk(d, &["claim", "--agent", "agent-1", "src/a.ts::bar"]));
    dir
}

fn head(d: &Path, rev: &str) -> String {
    let out = git(d, &["rev-parse", "--short=7", rev]);
    assert!(
        out.status.success(),
        "git rev-parse {rev}: {}",
        describe(&out)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Snapshot of the default (text) brief on the fixture.
#[test]
fn snapshot_dirty_tree_claim_and_conflict() {
    let dir = fixture("orient-snap");
    let d = dir.path();
    let text = stdout(&yonk(d, &["orient"]));
    let (main, base) = (head(d, "HEAD"), head(d, "HEAD~1"));
    let expected = format!(
        "main {main}, up: ahead 1, behind 1\n\
         U src/b.py  !hello\n\
         M src/a.ts  ~foo\n\
         untracked: 1\n\
         claim: src/a.ts::foo  agent-2 replace\n\
         packet: src/b.py  (yonk conflicts src/b.py)\n\
         log:\n  \
         {main} main: hello returns 2\n  \
         {base} base\n"
    );
    assert_eq!(text, expected);
}

/// The default output stays under 800 bytes (about 200 tokens) on the
/// fixture.
#[test]
fn default_output_is_under_800_bytes() {
    let dir = fixture("orient-size");
    let text = stdout(&yonk(dir.path(), &["orient"]));
    assert!(text.len() < 800, "{} bytes:\n{text}", text.len());
}

#[test]
fn json_has_every_section() {
    let dir = fixture("orient-json");
    let d = dir.path();
    let text = stdout(&yonk(d, &["orient", "--json"]));
    let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(v["schema"], "yonk/orient");
    assert_eq!(v["branch"], "main");
    assert_eq!(v["upstream"]["name"], "up");
    assert_eq!(v["upstream"]["ahead"], 1);
    assert_eq!(v["upstream"]["behind"], 1);
    assert_eq!(v["untracked"], 1);
    assert_eq!(v["clean"], false);
    let files = v["files"].as_array().unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["src/b.py", "src/a.ts"]);
    assert_eq!(files[1]["entities"][0]["name"], "foo");
    assert_eq!(files[1]["entities"][0]["change"], "modified");
    let claims = v["claims"].as_array().unwrap();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["agent"], "agent-2");
    assert_eq!(claims[0]["symbol"], "foo");
    assert_eq!(v["packets"], serde_json::json!(["src/b.py"]));
    assert_eq!(v["log"][0]["subject"], "main: hello returns 2");
    assert_eq!(v["log"].as_array().unwrap().len(), 2);
}

#[test]
fn clean_repo_without_upstream_is_two_lines_plus_log() {
    let dir = TempDir::new("orient-clean");
    let d = dir.path();
    ok(d, &["init", "-q", "-b", "main"]);
    write(d, "a.py", PY);
    commit(d, "one");
    let text = stdout(&yonk(d, &["orient"]));
    let h = head(d, "HEAD");
    assert_eq!(
        text,
        format!("main {h}, no upstream\nclean\nlog:\n  {h} one\n")
    );
}

#[test]
fn budget_caps_the_brief() {
    let dir = fixture("orient-budget");
    let text = stdout(&yonk(dir.path(), &["orient", "--budget", "10"]));
    assert!(text.contains("truncated"), "{text}");
    assert!(text.len() < 200, "{text}");
}

#[test]
fn outside_a_repo_is_an_error() {
    let dir = TempDir::new("orient-norepo");
    let out = yonk(dir.path(), &["orient"]);
    assert!(!out.status.success());
}

/// A claim on the old path of a renamed file still shows.
#[test]
fn claim_on_a_renamed_files_old_path_shows() {
    let dir = TempDir::new("orient-rename");
    let d = dir.path();
    ok(d, &["init", "-q", "-b", "main"]);
    write(d, "a.ts", TS);
    commit(d, "one");
    ok(d, &["mv", "a.ts", "b.ts"]);
    stdout(&yonk(d, &["claim", "--agent", "agent-2", "a.ts::foo"]));
    let text = stdout(&yonk(d, &["orient"]));
    assert!(text.contains("R b.ts <- a.ts"), "{text}");
    assert!(text.contains("claim: a.ts::foo  agent-2 replace"), "{text}");
}
