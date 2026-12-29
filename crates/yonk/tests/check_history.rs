//! `yonk check --history <N>`: run the built binary over real histories.
//! Local git only, no network. The one real break is the pair of
//! `check_cli.rs`: a rename in one change, a new caller of the old name in
//! another.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-history-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    cmd
}

impl Repo {
    fn new(name: &str) -> Self {
        let r = Repo(temp(name));
        std::fs::create_dir_all(&r.0).unwrap();
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn git(&self, args: &[&str]) -> String {
        let out = command("git", &self.0).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        std::fs::write(self.0.join(rel), text).unwrap();
    }

    /// Write `files`, commit them, and return the commit.
    fn commit(&self, msg: &str, files: &[(&str, &str)]) -> String {
        for (path, text) in files {
            self.write(path, text);
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A branch from `from` holding `files`; `main` is checked out again.
    fn branch(&self, name: &str, from: &str, files: &[(&str, &str)]) -> String {
        self.git(&["checkout", "-q", "-b", name, from]);
        let id = self.commit(name, files);
        self.git(&["checkout", "-q", "main"]);
        id
    }

    fn merge(&self, branch: &str) {
        self.git(&["merge", "-q", "--no-ff", "--no-edit", branch]);
    }

    /// Land `branch` as one commit with `title`.
    fn squash(&self, branch: &str, title: &str) {
        self.git(&["merge", "-q", "--squash", branch]);
        self.git(&["commit", "-q", "--allow-empty", "-m", title]);
    }

    fn pull_ref(&self, n: u32, id: &str) {
        self.git(&["update-ref", &format!("refs/pull/{n}/head"), id]);
    }

    fn check(&self, args: &[&str]) -> Output {
        command(env!("CARGO_BIN_EXE_yonk"), &self.0)
            .arg("check")
            .args(args)
            .output()
            .expect("run yonk check")
    }

    /// The text of `--history <args>`, after checking the exit code.
    fn text(&self, args: &[&str], code: i32) -> String {
        let out = self.check(&[&["--history"], args].concat());
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{text}{err}");
        assert!(text.contains("not proof that main broke"), "{text}");
        text
    }

    fn json(&self, args: &[&str], code: i32) -> Value {
        let out = self.check(&[&["--json", "--history"], args].concat());
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.code(), Some(code), "{text}");
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["schema"], "yonk/check-history");
        assert_eq!(v["schema_version"], 1);
        v
    }
}

/// `[found, checked, skipped, failed, stopped]`.
fn counts(v: &Value) -> [u64; 5] {
    ["found", "checked", "skipped", "failed", "stopped"].map(|k| v["summary"][k].as_u64().unwrap())
}

/// The change whose title is `title`.
fn change<'a>(v: &'a Value, title: &str) -> &'a Value {
    let all = v["changes"].as_array().unwrap();
    all.iter()
        .find(|c| c["title"] == title)
        .unwrap_or_else(|| panic!("no change {title:?} in {all:#?}"))
}

const PRICES: &str = "def net(gross):\n    return round(gross / 1.2, 2)\n";
const REPORT: &str =
    "from prices import net\n\n\ndef line(gross):\n    return f\"net {net(gross)}\"\n";
const PRICES_RENAMED: &str = "def net_price(gross):\n    return round(gross / 1.2, 2)\n";
const REPORT_RENAMED: &str =
    "from prices import net_price\n\n\ndef line(gross):\n    return f\"net {net_price(gross)}\"\n";
const SUMMARY: &str =
    "from prices import net\n\n\ndef total_net(grosses):\n    return sum(net(g) for g in grosses)\n";
const FINDING: &str = "summary.py:1: broken-reference: `net` was renamed or deleted by ours";

/// `prices.py` and its caller, and three branches from there: `rename`
/// renames `net`, `summary` adds a caller of `net`, `other` is unrelated.
fn fixture(name: &str) -> Repo {
    let r = Repo::new(name);
    r.commit("base", &[("prices.py", PRICES), ("report.py", REPORT)]);
    r.branch(
        "rename",
        "main",
        &[("prices.py", PRICES_RENAMED), ("report.py", REPORT_RENAMED)],
    );
    r.branch("summary", "main", &[("summary.py", SUMMARY)]);
    r.branch("other", "main", &[("other.py", "def other():\n    return 1\n")]);
    r
}

/// Four merges, `summary` the only break.
fn merges(name: &str) -> Repo {
    let r = fixture(name);
    r.branch("last", "main", &[("last.py", "def last():\n    return 2\n")]);
    for b in ["rename", "other", "summary", "last"] {
        r.merge(b);
    }
    r
}

#[test]
fn lists_the_one_break_among_good_merges() {
    let r = merges("merges");
    let text = r.text(&["4"], 2);
    let bad = r.git(&["rev-parse", "HEAD~1"]);
    assert!(
        text.starts_with(&format!("{} Merge branch 'summary'\n", &bad[..12])),
        "{text}"
    );
    assert!(text.contains(FINDING), "{text}");
    for good in ["rename", "other", "last"] {
        assert!(!text.contains(&format!("Merge branch '{good}'")), "{text}");
    }
    assert!(
        text.contains("The check would have stopped 1 of the 4 changes checked\n4 changes looked at: 4 checked, 0 skipped, 0 failed to run"),
        "{text}"
    );

    // The first commit has no parent: skipped, and counted.
    let v = r.json(&["200"], 2);
    assert_eq!(counts(&v), [5, 4, 1, 0, 1]);
    assert_eq!(v["summary"]["requested"], 200);
    assert_eq!(v["clear"], false);
    assert_eq!(change(&v, "base")["status"], "skipped");
    assert!(change(&v, "base")["findings"].is_null());

    // Only the good ones: no break.
    let text = r.text(&["1"], 0);
    assert!(text.contains("No breaks found in the 1 change checked"), "{text}");
    assert_eq!(r.json(&["1"], 0)["clear"], true);
}

#[test]
fn a_merge_reads_as_base_and_head_do() {
    let r = merges("same");
    // A merge with one conflicted file and one both-edited function.
    r.branch(
        "side",
        "main",
        &[
            ("notes.txt", "theirs\n"),
            ("other.py", "def other():\n    x = 1\n    return 1\n"),
        ],
    );
    r.commit(
        "main side",
        &[
            ("notes.txt", "ours\n"),
            ("other.py", "def other():\n    return 1\n    # done\n"),
        ],
    );
    let merge = ["merge", "-q", "--no-ff", "--no-edit", "-X", "ours", "side"];
    r.git(&merge);

    for strict in [false, true] {
        let flag: &[&str] = if strict { &["--strict"] } else { &[] };
        let v = r.json(&[&["6"], flag].concat(), 2);
        let mut seen = 0;
        for c in v["changes"].as_array().unwrap() {
            if c["base"].is_null() {
                assert_eq!(c["title"], "main side");
                continue;
            }
            let id = c["commit"].as_str().unwrap();
            let (base, head) = (format!("{id}^1"), format!("{id}^2"));
            let args = [&["--json", "--base", &base, "--head", &head], flag].concat();
            let one: Value = serde_json::from_slice(&r.check(&args).stdout).unwrap();
            for key in ["findings", "conflicts", "files"] {
                assert_eq!(c[key], one[key], "{key} of {c}");
            }
            assert_eq!(c["stopped"], !one["clear"].as_bool().unwrap());
            seen += 1;
        }
        assert_eq!(seen, 5);
        let side = change(&v, "Merge branch 'side'");
        assert_eq!(side["conflicts"], json!(["notes.txt"]));
        assert_eq!(side["findings"][0]["kind"], "both-edited");
        assert_eq!(side["stopped"], strict);
    }
    let text = r.text(&["6"], 2);
    assert!(text.contains("Not checked in 1 change above: 1 conflicted file"), "{text}");
    assert!(text.contains("1 change checked only had functions both sides edited"), "{text}");
}

#[test]
fn squashed_changes_need_their_pull_request_refs() {
    let r = fixture("squash");
    r.squash("rename", "Rename net (#1)");
    r.squash("summary", "Add a summary (#2)");
    r.commit("Revert \"x (#2)\"", &[("notes.txt", "direct\n")]);

    let text = r.text(&["3"], 0);
    assert!(text.starts_with("Nothing was checked\n"), "{text}");
    assert!(!text.contains("No breaks found"), "{text}");
    assert!(
        text.contains("3 changes looked at: 0 checked, 3 skipped, 0 failed to run"),
        "{text}"
    );
    // No remote to name yet.
    let line = |remote: &str| format!("git fetch {remote} \"+refs/pull/*/head:refs/pull/*/head\"");
    assert!(text.contains(&line("<remote>")), "{text}");
    r.git(&["remote", "add", "fork", "/nowhere"]);
    assert_eq!(r.json(&["3"], 0)["fetch"], line("fork"));
    r.git(&["remote", "add", "origin", "/nowhere"]);
    let v = r.json(&["3"], 0);
    assert_eq!(v["fetch"], line("origin"));
    assert!(v["clear"].is_null());
    assert_eq!(counts(&v), [3, 0, 3, 0, 0]);

    let head = r.git(&["rev-parse", "summary"]);
    r.pull_ref(1, "rename");
    r.pull_ref(2, "summary");
    let text = r.text(&["3"], 2);
    assert!(text.contains("Add a summary (#2)"), "{text}");
    assert!(text.contains(FINDING), "{text}");
    assert!(!text.contains("git fetch"), "{text}");
    let v = r.json(&["3"], 2);
    // The revert names #2 inside its title only: not that pull request.
    assert_eq!(counts(&v), [3, 2, 1, 0, 1]);
    assert!(change(&v, "Revert \"x (#2)\"")["pr"].is_null());
    let c = change(&v, "Add a summary (#2)");
    assert_eq!((&c["pr"], &c["head"]), (&json!(2), &json!(head)));
    assert_eq!(c["base"], r.git(&["rev-parse", "HEAD~2"]));
    assert!(v["fetch"].is_null());
}

#[test]
fn a_pull_request_head_that_moved_is_not_checked() {
    let r = fixture("moved");
    r.merge("other");
    r.commit("Already there (#1)", &[("a.txt", "a\n")]);
    r.pull_ref(1, "other");
    r.squash("summary", "Reused (#2)");
    let later = r.branch("again", "main", &[("b.txt", "b\n")]);
    r.pull_ref(2, &later);
    let v = r.json(&["2"], 0);
    assert_eq!(counts(&v), [2, 0, 2, 0, 0]);
    for (title, why) in [
        ("Already there (#1)", "already in the base"),
        ("Reused (#2)", "used again after the merge"),
    ] {
        let reason = change(&v, title)["reason"].as_str().unwrap();
        assert!(reason.contains(why), "{title}: {reason}");
    }
    assert!(v["fetch"].is_null() && v["clear"].is_null());
}

#[test]
fn a_shallow_clone_skips_what_it_cannot_see() {
    let r = merges("shallow-from");
    let url = format!("file://{}", r.0.display());
    let clone = |depth: &str| {
        let c = Repo(temp(&format!("shallow-{depth}")));
        let dir = c.0.to_str().unwrap().to_string();
        r.git(&["clone", "-q", "--depth", depth, &url, &dir]);
        c
    };
    // Only the tip: its parents are missing.
    let c = clone("1");
    let v = c.json(&["200"], 0);
    assert_eq!(counts(&v), [1, 0, 1, 0, 0]);
    assert_eq!(v["summary"]["shallow"], true);
    let text = c.text(&["200"], 0);
    assert!(text.starts_with("Nothing was checked\n"), "{text}");
    assert!(text.contains("git fetch --unshallow"), "{text}");

    // Each merge's sides are there, but not where they met.
    let v = clone("2").json(&["200"], 0);
    assert_eq!(counts(&v), [2, 0, 2, 0, 0]);
    let reason = v["changes"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("merge base"), "{reason}");

    // Deep enough for everything: the same as the full history.
    let v = clone("50").json(&["200"], 2);
    assert_eq!(counts(&v), [5, 4, 1, 0, 1]);
}

#[test]
fn an_empty_range_is_not_a_good_result() {
    let r = merges("empty");
    let unborn = Repo::new("unborn");
    for (repo, n) in [(&r, "0"), (&unborn, "5")] {
        let text = repo.text(&[n], 0);
        assert!(
            text.starts_with(
                "Nothing was checked\n0 changes looked at: 0 checked, 0 skipped, 0 failed to run\n"
            ),
            "{text}"
        );
        let v = repo.json(&[n], 0);
        assert_eq!(counts(&v), [0; 5]);
        assert!(v["clear"].is_null());
    }

    let none = Repo(temp("no-repo"));
    std::fs::create_dir_all(&none.0).unwrap();
    let out = none.check(&["--history", "5", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["schema"], "yonk/error");

    // `-C` names the repository.
    let dir = r.0.to_str().unwrap();
    let out = none.check(&["--history", "4", "-C", dir]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn a_missing_object_fails_its_change_only() {
    // The file is still in the working tree, where `git diff` would find it.
    let r = merges("missing");
    let blob = r.git(&["rev-parse", "last:last.py"]);
    let object = r.0.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    std::fs::remove_file(object).unwrap();
    let v = r.json(&["4"], 2);
    assert_eq!(counts(&v), [4, 3, 0, 1, 1]);
    let c = change(&v, "Merge branch 'last'");
    assert_eq!(c["status"], "failed");
    assert!(c["stopped"].is_null() && c["findings"].is_null());
    let text = r.text(&["1"], 0);
    assert!(text.starts_with("Nothing was checked\n"), "{text}");
    assert!(text.contains("0 skipped, 1 failed to run"), "{text}");
    assert!(
        text.contains("Merge branch 'last': 1 of the 7 file versions it reads are missing"),
        "{text}"
    );
}

#[test]
fn a_partial_clone_fails_what_it_cannot_read() {
    // The merge only adds a file. The clone's checkout has the files of the
    // tip, so what changed on main later is missing at the merge's base.
    for (later, status) in [("package.json", "failed"), ("logo.svg", "checked")] {
        let r = Repo::new(&format!("partial-from-{later}"));
        r.git(&["config", "uploadpack.allowFilter", "true"]);
        r.commit("base", &[("package.json", "{}\n"), ("logo.svg", "<svg/>\n")]);
        r.branch("add", "main", &[("add.py", "def add():\n    return 1\n")]);
        r.merge("add");
        r.commit("later", &[(later, "{ }\n")]);

        let c = Repo(temp(&format!("partial-{later}")));
        let (url, dir) = (format!("file://{}", r.0.display()), c.0.to_str().unwrap());
        r.git(&["clone", "-q", "--no-local", "--filter=blob:none", &url, dir]);
        let v = c.json(&["2"], 0);
        let merge = change(&v, "Merge branch 'add'");
        assert_eq!(merge["status"], status, "{later}: {merge}");
        if status == "failed" {
            assert_eq!(counts(&v), [2, 0, 1, 1, 0]);
            assert!(merge["findings"].is_null() && merge["stopped"].is_null());
            assert!(v["clear"].is_null());
            assert_eq!(
                merge["reason"],
                "1 unchanged file the check may read is missing from this partial clone"
            );
        }

        // The full history has it all.
        let v = r.json(&["2"], 0);
        assert_eq!(change(&v, "Merge branch 'add'")["status"], "checked");
    }
}

#[test]
fn odd_changes_do_not_stop_the_run() {
    let r = fixture("odd");
    r.merge("rename");
    r.merge("summary");
    // More than two parents, a title that is not UTF-8, and a merge that
    // conflicts in its only file.
    r.branch("o1", "main", &[("o1.txt", "1\n")]);
    r.branch("o2", "main", &[("o2.txt", "2\n")]);
    r.git(&["merge", "-q", "--no-ff", "-m", "octopus", "o1", "o2"]);
    std::fs::write(r.0.join(".git/title"), b"caf\xe9\n").unwrap();
    r.git(&["commit", "-q", "--allow-empty", "-F", ".git/title"]);
    r.branch("clash", "main", &[("o1.txt", "theirs\n")]);
    r.commit("ours", &[("o1.txt", "ours\n")]);
    r.git(&["merge", "-q", "--no-edit", "-X", "ours", "clash"]);

    let v = r.json(&["6"], 2);
    assert_eq!(counts(&v), [6, 2, 4, 0, 1]);
    let octopus = change(&v, "octopus")["reason"].as_str().unwrap();
    assert!(octopus.contains("more than two"), "{octopus}");
    let clash = change(&v, "Merge branch 'clash'");
    assert_eq!(clash["status"], "skipped");
    assert_eq!(clash["conflicts"], json!(["o1.txt"]));
    assert!(clash["stopped"].is_null());
}

#[test]
fn nothing_in_the_repository_changes() {
    let r = merges("read-only");
    r.pull_ref(1, "summary");
    r.write("prices.py", "dirty\n");
    r.write("new.py", "untracked\n");
    r.write("report.py", "staged\n");
    r.git(&["add", "report.py"]);
    let state = || {
        let index = std::fs::read(r.0.join(".git/index")).unwrap();
        // Without the lock, `status` would refresh the index itself.
        let status = r.git(&["--no-optional-locks", "status", "--porcelain"]);
        (index, r.git(&["for-each-ref"]), status)
    };
    let before = state();
    r.text(&["200"], 2);
    r.json(&["200"], 2);
    assert_eq!(before, state());
    assert_eq!(std::fs::read(r.0.join("prices.py")).unwrap(), b"dirty\n");
}

#[test]
fn history_stands_alone() {
    let r = Repo::new("flags");
    for args in [
        &["--history", "3", "HEAD"][..],
        &["--history", "3", "--base", "a", "--head", "b"],
        &["--history", "3", "--format", "text"],
        &["--history", "3", "--fix"],
        &["--history", "3", "--onto", "main"],
        &["--history", "3", "--hook", "post-merge"],
        &["--history", "-1"],
        &["--history", "all"],
        &["--history"],
    ] {
        let out = r.check(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(err.contains("error:"), "{args:?}: {err}");
    }
}
