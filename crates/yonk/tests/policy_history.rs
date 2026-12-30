//! `yonk policy check --history <N>`: run the built binary over real
//! histories. Local git only, no network.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

const POLICY: &str = r#"{ "rules": [
  { "name": "pay-docs-ok", "effect": "allow", "paths": ["pay/docs/"] },
  { "name": "no-agent-pay", "effect": "deny", "actors": ["agent"],
    "paths": ["pay/"], "message": "ask the pay team" },
  { "effect": "review", "paths": ["auth.py"], "entities": ["verify*"] },
  { "name": "never", "effect": "deny", "paths": ["nowhere/"] }
] }"#;
const AUTH: &str = "def verify(t):\n    return t\n\n\ndef logout():\n    return 0\n";
const CLAUDE: &str = "Claude <noreply@anthropic.com>";

/// A temp git repo with the policy beside it, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(self.config());
    }
}

fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ann")
        .env("GIT_AUTHOR_EMAIL", "ann@example.com")
        .env("GIT_COMMITTER_NAME", "Ann")
        .env("GIT_COMMITTER_EMAIL", "ann@example.com");
    cmd
}

impl Repo {
    /// An empty directory, and `POLICY` in a file beside it.
    fn empty(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-pol-hist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        std::fs::write(r.config(), POLICY).unwrap();
        r
    }

    /// A root commit titled `root` that has files under every rule.
    fn new(name: &str) -> Self {
        let r = Self::empty(name);
        r.git(&["init", "-q", "-b", "main"]);
        r.commit("root", &[("pay/a.py", "a = 0\n"), ("auth.py", AUTH)]);
        r
    }

    fn clone_with(&self, name: &str, flags: &[&str]) -> Self {
        let c = Self::empty(name);
        let url = format!("file://{}", self.0.display());
        let args = [&["clone", "-q"], flags, &[&url, c.0.to_str().unwrap()]].concat();
        self.git(&args);
        c
    }

    fn config(&self) -> PathBuf {
        self.0.with_extension("json")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = command("git", &self.0).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit_by(&self, author: &str, msg: &str, files: &[(&str, &str)]) {
        for (path, text) in files {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--author", author, "-m", msg]);
    }

    fn commit(&self, msg: &str, files: &[(&str, &str)]) {
        self.commit_by("Ann <ann@example.com>", msg, files);
    }

    /// Two commits by `author` on a branch, merged by Ann as `title`.
    fn merge(&self, author: &str, title: &str, files: [(&str, &str); 2]) {
        self.git(&["checkout", "-q", "-b", title]);
        self.commit_by(author, "one", &files[..1]);
        self.commit_by(author, "two", &files[1..]);
        self.git(&["checkout", "-q", "main"]);
        self.git(&["merge", "-q", "--no-ff", "-m", title, title]);
    }

    fn check(&self, args: &[&str]) -> Output {
        command(env!("CARGO_BIN_EXE_yonk"), &self.0)
            .args(["policy", "check", "--base", "main"])
            .args(args)
            .output()
            .expect("run yonk")
    }

    /// `--history <args>` with the policy beside the repo.
    fn history(&self, args: &[&str]) -> String {
        let config = self.config();
        let all = [&["--config", config.to_str().unwrap(), "--history"], args].concat();
        let out = self.check(&all);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let v: Value = serde_json::from_str(&self.history(&[args, &["--json"]].concat())).unwrap();
        assert_eq!(v["schema"], "yonk/policy-history");
        v
    }
}

/// `[found, allowed, review, denied, skipped, failed]`.
fn counts(v: &Value) -> [u64; 6] {
    ["found", "allowed", "review", "denied", "skipped", "failed"]
        .map(|k| v["summary"][k].as_u64().unwrap())
}

/// `(title, verdict, rules)` of every change, newest first.
fn verdicts(v: &Value) -> Vec<Value> {
    let all = v["changes"].as_array().unwrap();
    all.iter()
        .map(|c| json!([c["title"], c["verdict"], c["rules"]]))
        .collect()
}

/// The root, a merge that touches `pay/`, and squashes: one for each rule and
/// one for none.
fn fixture(name: &str) -> Repo {
    let r = Repo::new(name);
    r.merge(
        "Bob <bob@example.com>",
        "merge-pay",
        [("pay/a.py", "a = 1\n"), ("pay/b.py", "b = 1\n")],
    );
    let verify = AUTH.replace("return t", "return not t");
    r.commit("verify (#2)", &[("auth.py", &verify)]);
    r.commit(
        "logout (#3)",
        &[("auth.py", &verify.replace("return 0", "return 1"))],
    );
    r.commit("docs (#4)", &[("pay/docs/x.md", "x\n")]);
    r
}

#[test]
fn a_merge_and_a_squash_are_one_change_each() {
    let r = fixture("kinds");
    let v = r.json(&["50"]);
    assert_eq!(counts(&v), [5, 2, 1, 1, 1, 0], "{v:#}");
    assert_eq!(
        verdicts(&v),
        [
            json!(["docs (#4)", "allow", ["pay-docs-ok"]]),
            json!(["logout (#3)", "allow", []]),
            json!(["verify (#2)", "review", ["rule-3"]]),
            json!(["merge-pay", "deny", ["no-agent-pay"]]),
            json!(["root", null, null]),
        ]
    );
    let reason = v["changes"][4]["reason"].as_str().unwrap();
    assert!(reason.contains("root commit"), "{reason}");
    let rule = |i: usize| (&v["rules"][i]["rule"], &v["rules"][i]["changes"]);
    assert_eq!(rule(1), (&json!("no-agent-pay"), &json!(1)));
    assert_eq!(rule(3), (&json!("never"), &json!(0)));
    let example = &v["rules"][1]["examples"][0];
    assert_eq!(
        (&example["path"], &example["files"]),
        (&json!("pay/a.py"), &json!(2))
    );
    assert_eq!(v["rules"][2]["examples"][0]["entity"], "verify");

    // Only the newest two; another actor.
    assert_eq!(counts(&r.json(&["2"])), [2, 2, 0, 0, 0, 0]);
    let v = r.json(&["50", "--actor", "human"]);
    assert_eq!(counts(&v), [5, 3, 1, 0, 1, 0], "{v:#}");

    let text = r.history(&["50"]);
    for want in [
        "no-agent-pay: denied 1 change (ask the pay team)\n",
        " merge-pay\n    pay/a.py and 1 more file\n",
        "rule-3: sent to review 1 change\n",
        "    auth.py::verify\n",
        "never: denied 0 changes\n",
        "4 changes judged: 2 allowed, 1 sent to review, 1 denied (policy ",
        "5 changes looked at: 4 judged, 1 skipped, 0 failed to read\n",
    ] {
        assert!(text.contains(want), "no {want:?} in:\n{text}");
    }
    assert!(!text.contains("shallow"), "{text}");
}

#[test]
fn each_change_gets_the_verdict_of_the_plain_check() {
    let r = fixture("same");
    let config = r.config();
    for c in r.json(&["4"])["changes"].as_array().unwrap() {
        let head = c["commit"].as_str().unwrap();
        let out = command(env!("CARGO_BIN_EXE_yonk"), &r.0)
            .args(["policy", "check", "--json", "--base", &format!("{head}^1")])
            .args(["--head", head, "--config", config.to_str().unwrap()])
            .output()
            .unwrap();
        let plain: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(plain["verdict"], c["verdict"], "{c}");
    }
}

#[test]
fn the_newest_five_examples_are_shown() {
    let r = Repo::new("five");
    for i in 1..=7 {
        r.commit(&format!("pay {i}"), &[("pay/a.py", &format!("a = {i}\n"))]);
    }
    let v = r.json(&["7"]);
    assert_eq!(v["rules"][1]["changes"], 7);
    let shown = v["rules"][1]["examples"].as_array().unwrap();
    let titles: Vec<_> = shown.iter().map(|e| e["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["pay 7", "pay 6", "pay 5", "pay 4", "pay 3"]);
    let text = r.history(&["7"]);
    assert!(text.contains("  and 2 older\n"), "{text}");
}

#[test]
fn agent_authors_split_the_changes() {
    let r = Repo::new("authors");
    // The branch's authors count, not who pressed the merge button.
    r.merge(CLAUDE, "by-agent", [("pay/a.py", "a = 1\n"), ("x", "1\n")]);
    r.merge(
        "Bob <bob@example.com>",
        "by-human",
        [("pay/a.py", "a = 2\n"), ("x", "2\n")],
    );
    // A squash keeps the co-author line in the middle of its message.
    let msg = format!("squash (#3)\n\n* one\n\nco-authored-by: {CLAUDE}\n\n* two\n\nmore");
    r.commit(&msg, &[("pay/a.py", "a = 3\n")]);
    r.commit("human squash (#4)", &[("pay/a.py", "a = 4\n")]);

    let v = r.json(&["4", "--agent-authors", "*@anthropic.com"]);
    let got: Vec<_> = v["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| json!([c["title"], c["actor"], c["verdict"]]))
        .collect();
    assert_eq!(
        got,
        [
            json!(["human squash (#4)", "human", "allow"]),
            json!(["squash (#3)", "agent", "deny"]),
            json!(["by-human", "human", "allow"]),
            json!(["by-agent", "agent", "deny"]),
        ]
    );
    assert_eq!(
        v["actors"],
        json!([
            {"actor": "agent", "judged": 2, "allowed": 0, "review": 0, "denied": 2},
            {"actor": "human", "judged": 2, "allowed": 2, "review": 0, "denied": 0},
        ])
    );
    // Any of several globs.
    let v = r.json(&["4", "--agent-authors", "nobody", "--agent-authors", "BOB"]);
    assert_eq!(v["changes"][2]["actor"], "agent");
    assert_eq!(counts(&v), [4, 3, 0, 1, 0, 0]);
    let text = r.history(&["4", "--agent-authors", "claude"]);
    let want = "  by agents, 2 changes: 0 allowed, 0 sent to review, 2 denied\n";
    assert!(text.contains(want), "{text}");
}

#[test]
fn a_shallow_clone_says_what_it_cannot_see() {
    let r = fixture("shallow-from");
    let c = r.clone_with("shallow-3", &["--depth", "3"]);
    let v = c.json(&["50"]);
    // The oldest of the three has no parent here.
    assert_eq!(counts(&v), [3, 2, 0, 0, 1, 0], "{v:#}");
    assert_eq!(v["summary"]["shallow"], true);
    let text = c.history(&["50"]);
    assert!(text.contains("cut off by the shallow clone"), "{text}");
    assert!(text.contains("This clone is shallow: "), "{text}");

    let text = r
        .clone_with("shallow-1", &["--depth", "1"])
        .history(&["50"]);
    assert!(text.contains("Nothing was judged"), "{text}");

    // The merge's sides are there, but not all of its commits: it can be
    // judged, but not by its authors.
    let c = r.clone_with("shallow-5", &["--depth", "5"]);
    assert_eq!(verdicts(&c.json(&["4"]))[3][1], "deny");
    let v = c.json(&["4", "--agent-authors", "bob"]);
    assert_eq!(v["changes"][3]["status"], "skipped", "{v:#}");
}

#[test]
fn a_partial_clone_fails_what_it_cannot_read() {
    let r = fixture("partial-from");
    r.git(&["config", "uploadpack.allowFilter", "true"]);
    let c = r.clone_with("partial", &["--no-local", "--filter=blob:none"]);
    let v = c.json(&["4"]);
    // `logout` would match the rule on `verify*` if its functions were
    // unknown.
    assert_eq!(v["changes"][1]["status"], "failed", "{v:#}");
    assert!(v["changes"][1]["verdict"].is_null());
    assert_eq!(v["summary"]["review"], 0);
    let text = c.history(&["4"]);
    assert!(text.contains(" 0 skipped, 3 failed to read\n"), "{text}");
}

#[test]
fn the_policy_is_the_one_on_the_base_or_none() {
    let r = fixture("on-base");
    let out = r.check(&["--history", "9"]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("no policy found"));
    let out = r.check(&["--history", "9", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["policy"].is_null() && v["note"].is_string(), "{v}");

    // Today's policy judges the changes before it.
    r.commit("rules", &[(".yonk/policy.json", POLICY)]);
    let out = r.check(&["--history", "9", "--json"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["policy"], "main:.yonk/policy.json");
    assert_eq!(counts(&v), [6, 3, 1, 1, 1, 0]);
}

#[test]
fn errors_exit_2() {
    let r = fixture("errors");
    let bad = |text: &str| std::fs::write(r.config(), text).unwrap();
    let config = r.config();
    let config = config.to_str().unwrap();
    for text in [
        "{",
        r#"{"rules": [{"effect": "stop"}]}"#,
        r#"{"rules": [{"effect": "deny", "paths": [""]}]}"#,
    ] {
        bad(text);
        let out = r.check(&["--history", "9", "--config", config, "--json"]);
        assert_eq!(out.status.code(), Some(2), "{text}: {out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["schema"], "yonk/error");
        assert!(String::from_utf8_lossy(&out.stderr).contains("invalid policy"));
    }
    bad(POLICY);
    for args in [
        &["--history", "9", "--config", "missing.json"][..],
        &["--history", "9", "--head", "main"],
        &["--history", "9", "--agent-authors", ""],
        &["--history", "9", "--agent-authors", "*", "--actor", "bot"],
        &["--agent-authors", "*"],
        &["--history", "x"],
    ] {
        let out = r.check(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
    }
    let out = command(env!("CARGO_BIN_EXE_yonk"), &r.0)
        .args(["policy", "check", "--base", "nope", "--history", "9"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
}

#[test]
fn nothing_in_the_repository_changes() {
    let r = fixture("read-only");
    std::fs::write(r.0.join("auth.py"), "dirty\n").unwrap();
    let state = || {
        [
            r.git(&["status", "--porcelain"]),
            r.git(&["for-each-ref"]),
            r.git(&["count-objects", "-v"]),
        ]
    };
    let before = state();
    r.history(&["50", "--agent-authors", "*"]);
    assert_eq!(state(), before);
}
