//! `yonk queue run` obeys `.yonk/policy.json` as committed on the target.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};

const POLICY: &str = r#"{ "rules": [
  { "name": "no-agent-payments", "effect": "deny", "actors": ["agent"],
    "paths": ["payments/"], "message": "agents can't change payments/" },
  { "name": "auth-review", "effect": "review", "paths": ["src/auth.ts"], "entities": ["verify*"] }
] }"#;

const AUTH: &str = "export function verifyToken(t: string): boolean {\n  return t.length > 0;\n}\n\nexport function logout(): void {\n  return;\n}\n";
const CHARGE: &str =
    "def charge(amount):\n    return amount\n\n\ndef refund(amount):\n    return -amount\n";
const UTIL: &str =
    "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n";

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
}

impl Repo {
    /// `main` has the policy (unless `None`), and HEAD is on a scratch branch
    /// so that the queue can move `main`.
    fn new(name: &str, policy: Option<&str>) -> Repo {
        let dir =
            std::env::temp_dir().join(format!("yonk-queue-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        repo.git(&["init", "-q", "-b", "main"]);
        if let Some(policy) = policy {
            repo.write(".yonk/policy.json", policy);
        }
        repo.write("payments/charge.py", CHARGE);
        repo.write("src/auth.ts", AUTH);
        repo.write("lib/util.py", UTIL);
        repo.write("README.md", "hi\n");
        repo.commit("base");
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = hermetic(Command::new("git").arg("-C").arg(&self.0).args(args))
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// Branch `pr<n>` off main with `files` written.
    fn branch(&self, n: u64, files: &[(&str, &str)]) {
        self.git(&["checkout", "-q", "-B", &format!("pr{n}"), "main"]);
        for (path, text) in files {
            self.write(path, text);
        }
        self.commit(&format!("pr {n}"));
        self.git(&["checkout", "-q", "scratch"]);
    }

    fn enqueue(&self, n: u64, extra: &[&str]) {
        let (pr, head) = (n.to_string(), format!("pr{n}"));
        let args = ["enqueue", "--pr", &pr, "--head", &head];
        ok(self.queue(&[&args[..], extra].concat()));
    }

    fn pr(&self, n: u64, files: &[(&str, &str)]) {
        self.branch(n, files);
        self.enqueue(n, &[]);
    }

    fn queue(&self, args: &[&str]) -> Output {
        let yonk = env!("CARGO_BIN_EXE_yonk");
        hermetic(
            Command::new(yonk)
                .arg("queue")
                .arg("-C")
                .arg(&self.0)
                .args(args),
        )
        .env("HOME", &self.0)
        .output()
        .expect("yonk runs")
    }

    fn run(&self) -> String {
        ok(self.queue(&["run", "--test-cmd", "true"]))
    }

    fn status(&self, extra: &[&str]) -> Value {
        let args = [&["status", "--json"][..], extra].concat();
        serde_json::from_str(&ok(self.queue(&args))).unwrap()
    }

    fn main(&self) -> String {
        self.git(&["rev-parse", "main"])
    }

    fn on_main(&self, path: &str) -> String {
        self.git(&["show", &format!("main:{path}")])
    }

    /// Why `pr` left the queue.
    fn ejected(&self, pr: u64) -> String {
        let status = self.status(&[]);
        let log = status["log"].as_array().unwrap();
        let event = log
            .iter()
            .find(|e| e["event"] == "ejected" && e["pr"] == pr)
            .unwrap_or_else(|| panic!("#{pr} was not ejected: {status}"));
        event["reason"].as_str().unwrap().to_string()
    }
}

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "yonk failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn charge_edit() -> String {
    CHARGE.replace("return amount", "return amount * 2")
}

#[test]
fn a_denied_pr_is_ejected_and_the_others_land() {
    let repo = Repo::new("deny", Some(POLICY));
    repo.pr(1, &[("README.md", "hello\n")]);
    repo.pr(2, &[("payments/charge.py", &charge_edit())]);
    repo.pr(
        3,
        &[("lib/util.py", &UTIL.replace("return 3", "return 30"))],
    );
    repo.run();
    assert_eq!(repo.on_main("README.md"), "hello");
    assert!(repo.on_main("lib/util.py").contains("return 30"));
    assert_eq!(repo.on_main("payments/charge.py"), CHARGE.trim());
    let reason = repo.ejected(2);
    assert!(reason.starts_with("policy: payments/charge.py"), "{reason}");
    assert!(reason.contains("by rule no-agent-payments"), "{reason}");
    assert!(reason.contains("agents can't change payments/"), "{reason}");

    let status = repo.status(&["--pr", "2"]);
    let failure = &status["pr_status"]["failure"];
    assert_eq!(failure["kind"], "policy", "{status}");
    let text = ok(repo.queue(&["status", "--pr", "2"]));
    assert!(
        text.contains("Refused by the repository's policy"),
        "{text}"
    );
    let stats: Value = serde_json::from_str(&ok(repo.queue(&["stats", "--json"]))).unwrap();
    assert_eq!(stats["sent_back"]["policy"], 1, "{stats}");
    assert_eq!(stats["sent_back"]["total"], 1, "{stats}");
}

#[test]
fn a_person_may_do_what_the_rule_denies_an_agent() {
    let repo = Repo::new("human", Some(POLICY));
    repo.branch(1, &[("payments/charge.py", &charge_edit())]);
    repo.enqueue(1, &["--actor", "human"]);
    repo.pr(2, &[("README.md", "hello\n")]);
    assert_eq!(repo.status(&[])["actors"]["1"], "human");
    repo.run();
    assert!(repo.on_main("payments/charge.py").contains("amount * 2"));
    assert_eq!(repo.on_main("README.md"), "hello");
    assert!(repo.status(&[]).get("actors").is_none());
}

#[test]
fn queueing_again_without_actor_is_an_agents_again() {
    let repo = Repo::new("requeue", Some(POLICY));
    repo.branch(1, &[("payments/charge.py", &charge_edit())]);
    repo.enqueue(1, &["--actor", "human"]);
    repo.enqueue(1, &[]);
    let before = repo.main();
    repo.run();
    assert_eq!(repo.main(), before);
    repo.ejected(1);
}

#[test]
fn a_review_rule_sends_the_pr_back_for_a_person() {
    let repo = Repo::new("review", Some(POLICY));
    let edit = AUTH.replace("t.length > 0", "t.length > 8");
    repo.branch(1, &[("src/auth.ts", &edit)]);
    repo.enqueue(1, &["--actor", "human"]);
    let other = AUTH.replace("return;\n", "return undefined;\n");
    repo.branch(2, &[("src/auth.ts", &other)]);
    repo.enqueue(2, &[]);
    repo.run();
    let reason = repo.ejected(1);
    assert!(reason.contains("by rule auth-review"), "{reason}");
    assert!(reason.contains("a person has to approve it"), "{reason}");
    assert!(reason.starts_with("policy: "), "{reason}");
    // Another entity of the same file is allowed.
    assert!(repo.on_main("src/auth.ts").contains("return undefined"));
}

#[test]
fn a_pr_cannot_loosen_the_policy_it_is_judged_by() {
    let repo = Repo::new("self", Some(POLICY));
    let loose = r#"{ "rules": [] }"#;
    repo.pr(
        1,
        &[
            (".yonk/policy.json", loose),
            ("payments/charge.py", &charge_edit()),
        ],
    );
    let before = repo.main();
    repo.run();
    assert_eq!(repo.main(), before);
    repo.ejected(1);
}

#[test]
fn a_policy_change_earlier_in_the_batch_does_not_count_yet() {
    let repo = Repo::new("batched", Some(POLICY));
    repo.pr(1, &[(".yonk/policy.json", r#"{ "rules": [] }"#)]);
    repo.pr(2, &[("payments/charge.py", &charge_edit())]);
    repo.run();
    assert_eq!(repo.on_main(".yonk/policy.json"), r#"{ "rules": [] }"#);
    assert_eq!(repo.on_main("payments/charge.py"), CHARGE.trim());
    repo.ejected(2);
}

#[test]
fn an_entity_rule_holds_for_a_file_that_cannot_be_parsed() {
    let repo = Repo::new("unparsed", Some(POLICY));
    repo.pr(1, &[("src/auth.ts", "export function ( {{{\n")]);
    let before = repo.main();
    repo.run();
    assert_eq!(repo.main(), before);
    assert!(repo.ejected(1).contains("by rule auth-review"));
}

#[test]
fn an_edit_that_the_merge_moves_into_a_protected_directory_is_denied() {
    let repo = Repo::new("moved", Some(POLICY));
    repo.pr(
        1,
        &[("lib/util.py", &UTIL.replace("return 3", "return 30"))],
    );
    // Main moves the file after the PR branched: the merge follows it.
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["mv", "lib/util.py", "payments/util.py"]);
    repo.commit("move");
    repo.git(&["checkout", "-q", "scratch"]);
    let before = repo.main();
    repo.run();
    assert_eq!(repo.main(), before);
    let reason = repo.ejected(1);
    assert!(reason.contains("payments/util.py"), "{reason}");
}

#[test]
fn a_submodule_bump_counts_as_a_change() {
    let repo = Repo::new("submodule", Some(POLICY));
    let id = repo.main();
    repo.git(&["checkout", "-q", "-B", "pr1", "main"]);
    let link = format!("160000,{id},payments/vendor");
    repo.git(&["update-index", "--add", "--cacheinfo", &link]);
    repo.git(&["commit", "-q", "-m", "pr 1"]);
    repo.git(&["checkout", "-q", "-f", "scratch"]);
    repo.enqueue(1, &[]);
    let before = repo.main();
    repo.run();
    assert_eq!(repo.main(), before);
    assert!(repo.ejected(1).contains("payments/vendor"));
}

#[test]
fn a_policy_that_changes_while_a_batch_is_tested_is_obeyed() {
    let repo = Repo::new("during", Some(r#"{ "rules": [] }"#));
    repo.pr(1, &[("payments/charge.py", &charge_edit())]);
    // The new policy, as a commit the test command puts on main.
    repo.git(&["checkout", "-q", "-B", "strict", "main"]);
    repo.write(".yonk/policy.json", POLICY);
    repo.commit("strict");
    repo.git(&["checkout", "-q", "scratch"]);
    let strict = repo.git(&["rev-parse", "strict"]);
    let test = format!(
        "git -C '{}' update-ref refs/heads/main {strict}",
        repo.0.display()
    );
    let out = ok(repo.queue(&["run", "--test-cmd", &test]));
    assert!(out.contains("main moved"), "{out}");
    assert_eq!(repo.main(), strict);
    repo.ejected(1);
}

#[test]
fn a_policy_that_cannot_be_read_stops_the_queue() {
    for (name, broken) in [("syntax", "{ rules"), ("key", r#"{ "rule": [] }"#)] {
        let repo = Repo::new(name, Some(broken));
        repo.pr(1, &[("README.md", "hello\n")]);
        let before = repo.main();
        let out = repo.queue(&["run", "--test-cmd", "true"]);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("invalid policy"), "{err}");
        assert_eq!(repo.main(), before);
        assert_eq!(repo.status(&[])["entries"][0]["pr"], 1);
    }
}

#[test]
fn without_a_policy_file_nothing_changes() {
    let repo = Repo::new("none", None);
    repo.pr(1, &[("payments/charge.py", &charge_edit())]);
    repo.run();
    assert!(repo.on_main("payments/charge.py").contains("amount * 2"));
}

#[test]
fn a_trial_and_a_squash_and_a_quick_check_obey_it_too() {
    let repo = Repo::new("modes", Some(POLICY));
    repo.pr(1, &[("README.md", "hello\n")]);
    repo.pr(2, &[("payments/charge.py", &charge_edit())]);
    let before = repo.main();
    let out = ok(repo.queue(&["run", "--watch-only", "--test-cmd", "true"]));
    assert!(out.contains("would send back #2: policy: "), "{out}");
    assert_eq!(repo.main(), before);
    ok(repo.queue(&[
        "run",
        "--method",
        "squash",
        "--quick-cmd",
        "true",
        "--test-cmd",
        "true",
    ]));
    assert_eq!(repo.on_main("README.md"), "hello");
    assert_eq!(repo.on_main("payments/charge.py"), CHARGE.trim());
    repo.ejected(2);
}

#[test]
fn a_policy_that_lands_ahead_in_a_parallel_train_is_obeyed() {
    let repo = Repo::new("train", None);
    repo.pr(1, &[(".yonk/policy.json", POLICY)]);
    repo.pr(2, &[("payments/new.py", "x = 1\n")]);
    let args = ["run", "--parallel", "2", "--max-batch", "1"];
    ok(repo.queue(&[&args[..], &["--test-cmd", "true"]].concat()));
    assert_eq!(repo.on_main(".yonk/policy.json"), POLICY.trim());
    let reason = repo.ejected(2);
    assert!(reason.starts_with("policy: "), "{reason}");
    let files = repo.git(&["ls-tree", "-r", "--name-only", "main"]);
    assert!(!files.contains("payments/new.py"), "{files}");
}

/// One line of the file for `--reviews`, as GitHub answers: `reviews` are
/// (login, state, commit).
fn reviews_of(pr: u64, head: &str, reviews: &[(&str, &str, &str)]) -> String {
    let nodes: Vec<Value> = reviews
        .iter()
        .map(|(login, state, commit)| {
            json!({
                "state": state, "authorCanPushToRepository": true, "commit": {"oid": commit},
                "author": {"__typename": "User", "login": login},
            })
        })
        .collect();
    let answer = json!({
        "number": pr, "headRefOid": head, "author": {"__typename": "User", "login": "ann"},
        "latestOpinionatedReviews": {"nodes": nodes},
    });
    format!("{answer}\n")
}

impl Repo {
    fn head(&self, n: u64) -> String {
        self.git(&["rev-parse", &format!("pr{n}")])
    }

    /// `yonk queue run` with these answers.
    fn run_reviewed(&self, answers: &str, extra: &[&str]) -> String {
        let file = self.0.join(".git/reviews");
        std::fs::write(&file, answers).unwrap();
        let args = ["run", "--test-cmd", "true", "--reviews"];
        ok(self.queue(&[&args[..], &[file.to_str().unwrap()], extra].concat()))
    }

    fn queued(&self) -> Vec<u64> {
        let status = self.status(&[]);
        let entries = status["entries"].as_array().unwrap().iter();
        entries.map(|e| e["pr"].as_u64().unwrap()).collect()
    }
}

/// #1 needs a review; #2 edits the same function's file, and #3 another one.
fn reviewed_repo(name: &str) -> Repo {
    let repo = Repo::new(name, Some(POLICY));
    let edit = AUTH.replace("t.length > 0", "t.length > 8");
    repo.pr(1, &[("src/auth.ts", &edit)]);
    let other = AUTH.replace("return;\n", "return undefined;\n");
    repo.pr(2, &[("src/auth.ts", &other)]);
    repo.pr(3, &[("README.md", "hello\n")]);
    repo
}

#[test]
fn a_pr_that_needs_a_review_waits_and_lands_once_approved() {
    for (name, extra) in [
        ("wait-serial", &[][..]),
        ("wait-quick", &["--quick-cmd", "true"]),
        ("wait-train", &["--parallel", "2", "--max-batch", "1"]),
        ("wait-squash", &["--method", "squash"]),
    ] {
        let repo = reviewed_repo(name);
        let head = repo.head(1);
        let out = repo.run_reviewed(&reviews_of(1, &head, &[]), extra);
        assert!(out.contains("#1 waits: src/auth.ts"), "{out}");
        assert!(out.contains("1 pull request still queued"), "{out}");
        assert_eq!(repo.queued(), [1], "{name}");
        assert_eq!(repo.on_main("README.md"), "hello");
        assert!(repo.on_main("src/auth.ts").contains("return undefined"));
        assert!(repo.on_main("src/auth.ts").contains("t.length > 0"));

        let text = ok(repo.queue(&["status", "--pr", "1"]));
        let waits = text.lines().find_map(|l| l.strip_prefix("Waiting: "));
        let waits = waits.unwrap_or_else(|| panic!("{text}"));
        assert!(waits.contains("by rule auth-review"), "{waits}");
        assert!(waits.contains(&head[..10]), "{waits}");
        assert!(waits.contains("needs the approval of a person"), "{waits}");
        assert_eq!(repo.status(&["--pr", "1"])["pr_status"]["waiting"], waits);

        // The same again saves nothing new.
        let saved = repo.git(&["rev-parse", "refs/yonk/queue"]);
        repo.run_reviewed(&reviews_of(1, &head, &[]), extra);
        assert_eq!(repo.git(&["rev-parse", "refs/yonk/queue"]), saved);

        let approved = reviews_of(1, &head, &[("bob", "APPROVED", &head)]);
        repo.run_reviewed(&approved, extra);
        assert!(repo.queued().is_empty());
        assert!(repo.on_main("src/auth.ts").contains("t.length > 8"));
    }
}

/// A short outage of the server that the queue is on: the first save of who
/// waits fails, all five tries of it, and a later step of the run saves it.
#[cfg(unix)]
#[test]
fn who_waits_is_saved_later_in_the_run_if_it_failed_once() {
    use std::os::unix::fs::PermissionsExt;
    // Refuses to save who waits as often as the file says.
    const HOOK: &str = r#"#!/bin/sh
[ "$1" = prepared ] || exit 0
while read -r _ new ref; do
  [ "$ref" = refs/yonk/queue ] || continue
  git log -1 --format=%B "$new" | grep -q '^Yonk-Wait: ' || continue
  left=$(cat "$(git rev-parse --git-dir)/refuse")
  [ "$left" -gt 0 ] || continue
  echo $((left - 1)) > "$(git rev-parse --git-dir)/refuse"
  exit 1
done
exit 0
"#;
    for (name, extra, refuse, saved) in [
        ("save-serial", &[][..], 5, true),
        ("save-train", &["--parallel", "2", "--max-batch", "1"], 5, true),
        // Down until the run ends: the next one saves it.
        ("save-never", &[], 1000, false),
    ] {
        let repo = reviewed_repo(name);
        repo.write(".git/hooks/reference-transaction", HOOK);
        let hook = repo.0.join(".git/hooks/reference-transaction");
        std::fs::set_permissions(&hook, PermissionsExt::from_mode(0o755)).unwrap();
        repo.write(".git/refuse", &refuse.to_string());
        let answers = reviews_of(1, &repo.head(1), &[]);
        repo.write(".git/reviews", &answers);
        let file = repo.0.join(".git/reviews");
        let args = ["run", "--test-cmd", "true", "--reviews"];
        let out = repo.queue(&[&args[..], &[file.to_str().unwrap()], extra].concat());
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        let log = ok(out);
        let count = |text: &str, part: &str| text.matches(part).count();
        assert_eq!(count(&log, "#1 waits: "), 1, "{name}: {log}");
        assert_eq!(count(&err, "can't save which PRs wait"), 1, "{name}: {err}");
        assert_eq!(repo.queued(), [1], "{name}");

        let waiting = || repo.status(&["--pr", "1"])["pr_status"]["waiting"].is_string();
        assert_eq!(waiting(), saved, "{name}: {err}");
        repo.write(".git/refuse", "0");
        repo.run_reviewed(&answers, extra);
        assert!(waiting(), "{name}");
        // Saved once, by whichever run could.
        let all = repo.git(&["log", "--format=%B", "refs/yonk/queue"]);
        assert_eq!(count(&all, "Yonk-Wait: #1 "), 1, "{name}: {all}");
    }
}

/// CI is down while #1 waits for an approval: #1 is told of the approval, #3
/// of the outage, and neither is sent back.
#[test]
fn an_outage_and_a_missing_approval_are_told_apart() {
    for (name, extra) in [
        ("outage-serial", &["--max-batch", "8"][..]),
        ("outage-train", &["--parallel", "2", "--max-batch", "1"]),
    ] {
        let repo = reviewed_repo(name);
        let (main, head) = (repo.main(), repo.head(1));
        let file = repo.0.join(".git/reviews");
        let run = |answers: &str| {
            std::fs::write(&file, answers).unwrap();
            let args = ["queue", "run", "--test-cmd", "exit 75", "--reviews"];
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
            let out = hermetic(&mut cmd)
                .current_dir(&repo.0)
                .env("YONK_QUEUE_OUTAGE_WAIT", "0")
                .args(args)
                .arg(&file)
                .args(extra)
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(4), "{log}");
            assert!(log.contains("stopped after 3 tries"), "{log}");
            assert!(!log.contains("still queued"), "{log}");
            assert!(!log.contains("warning"), "{log}");
            assert_eq!(repo.queued(), [1, 2, 3], "{log}");
            assert_eq!(repo.main(), main);
            assert_eq!(repo.status(&[])["log"], json!([]));
            log
        };
        let status = |pr: &str| {
            let said = ok(repo.queue(&["status", "--pr", pr]));
            (said, repo.status(&["--pr", pr]))
        };
        let down = "\nwaiting: CI could not be reached since 20";

        let log = run(&reviews_of(1, &head, &[]));
        assert!(log.contains("#1 waits: src/auth.ts"), "{log}");
        let (said, json) = status("1");
        assert!(said.contains("\nWaiting: src/auth.ts"), "{said}");
        assert!(!said.contains(down), "{said}");
        assert!(json["pr_status"]["waiting"].is_string(), "{json}");
        let (said, json) = status("3");
        assert!(said.contains(down), "{said}");
        assert!(!said.contains("Waiting: "), "{said}");
        assert!(json["pr_status"]["waiting"].is_null(), "{json}");
        assert!(json["outage"]["since"].is_u64(), "{json}");

        // Approved, and CI is still down: now it waits for CI like the others.
        run(&reviews_of(1, &head, &[("bob", "APPROVED", &head)]));
        let (said, _) = status("1");
        assert!(said.contains(down), "{said}");
        assert!(!said.contains("Waiting: "), "{said}");
    }
}

#[test]
fn an_approval_that_does_not_count_lands_nothing() {
    let repo = reviewed_repo("not-counted");
    repo.run_reviewed("", &[]);
    let (before, old) = (repo.main(), repo.head(1));
    // Approved, then a new commit that is queued again.
    let more = AUTH.replace("t.length > 0", "t.length > 1");
    repo.pr(1, &[("src/auth.ts", &more)]);
    let head = repo.head(1);
    for (answers, want) in [
        (String::new(), "could not be read"),
        (
            "gh: HTTP 502\n".into(),
            "could not be read",
        ),
        (
            reviews_of(1, &head, &[("bob", "APPROVED", &old)]),
            "bob (approved another commit)",
        ),
        (
            reviews_of(1, &old, &[("bob", "APPROVED", &old)]),
            "but the pull request was at",
        ),
        (
            reviews_of(1, &head, &[("bob", "DISMISSED", &head)]),
            "bob (dismissed)",
        ),
        (
            reviews_of(1, &head, &[("ann", "APPROVED", &head)]),
            "ann (opened the pull request)",
        ),
        (
            reviews_of(2, &head, &[("bob", "APPROVED", &head)]),
            "could not be read",
        ),
    ] {
        let out = repo.run_reviewed(&answers, &[]);
        assert!(out.contains(want), "{out} has no {want:?}");
        assert_eq!(repo.main(), before);
        assert_eq!(repo.queued(), [1]);
    }
    // No file at all.
    let args = ["run", "--test-cmd", "true", "--reviews", "/nowhere/reviews"];
    let out = repo.queue(&args);
    assert!(String::from_utf8_lossy(&out.stderr).contains("can't read the reviews"));
    ok(out);
    assert_eq!((repo.main(), repo.queued()), (before, vec![1]));
}

#[test]
fn an_approval_does_not_lift_a_deny_rule() {
    let repo = Repo::new("deny-approved", Some(POLICY));
    let edit = AUTH.replace("t.length > 0", "t.length > 8");
    repo.pr(
        1,
        &[
            ("src/auth.ts", &edit),
            ("payments/charge.py", &charge_edit()),
        ],
    );
    let (before, head) = (repo.main(), repo.head(1));
    let approved = reviews_of(1, &head, &[("bob", "APPROVED", &head)]);
    repo.run_reviewed(&approved, &[]);
    assert_eq!(repo.main(), before);
    assert!(repo.ejected(1).contains("by rule no-agent-payments"));
}

#[test]
fn only_the_merge_shows_that_it_needs_a_review() {
    let policy = r#"{ "rules": [{ "name": "pay", "effect": "review", "paths": ["payments/"] }] }"#;
    let repo = Repo::new("moved-review", Some(policy));
    let edit = UTIL.replace("return 3", "return 30");
    repo.pr(1, &[("lib/util.py", &edit)]);
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["mv", "lib/util.py", "payments/util.py"]);
    repo.commit("move");
    repo.git(&["checkout", "-q", "scratch"]);
    let (before, head) = (repo.main(), repo.head(1));
    repo.run_reviewed(&reviews_of(1, &head, &[]), &[]);
    assert_eq!((repo.main(), repo.queued()), (before, vec![1]));
    repo.run_reviewed(
        &reviews_of(1, &head, &[("bob", "APPROVED", &head)]),
        &[],
    );
    assert!(repo.on_main("payments/util.py").contains("return 30"));
}

#[test]
fn a_policy_that_lands_first_makes_the_next_batch_wait() {
    let repo = Repo::new("train-review", None);
    repo.pr(1, &[(".yonk/policy.json", POLICY)]);
    let edit = AUTH.replace("t.length > 0", "t.length > 8");
    repo.pr(2, &[("src/auth.ts", &edit)]);
    repo.run_reviewed("", &["--parallel", "2", "--max-batch", "1"]);
    assert_eq!(repo.on_main(".yonk/policy.json"), POLICY.trim());
    assert_eq!(repo.on_main("src/auth.ts"), AUTH.trim());
    assert_eq!(repo.queued(), [2]);

    // And one that drops the rule lets it go on in the same run.
    repo.branch(3, &[(".yonk/policy.json", r#"{ "rules": [] }"#)]);
    repo.enqueue(3, &[]);
    repo.run_reviewed("", &[]);
    assert!(repo.queued().is_empty());
    assert!(repo.on_main("src/auth.ts").contains("t.length > 8"));
}

#[test]
fn a_trial_says_who_would_wait_and_saves_nothing() {
    let repo = reviewed_repo("trial-review");
    let (before, saved) = (repo.main(), repo.git(&["rev-parse", "refs/yonk/queue"]));
    let out = repo.run_reviewed("", &["--watch-only"]);
    assert!(out.contains("trial: #1 would wait: "), "{out}");
    assert!(out.contains("would land"), "{out}");
    assert_eq!(repo.main(), before);
    assert_eq!(repo.git(&["rev-parse", "refs/yonk/queue"]), saved);
}

#[test]
fn a_broken_main_is_tried_again_next_to_a_pr_that_waits() {
    let repo = reviewed_repo("broken");
    let marker = repo.0.join(".git/broken");
    std::fs::write(&marker, "").unwrap();
    let test = format!("test ! -e '{}'", marker.display());
    let head = repo.head(1);
    let run = |answers: &str| {
        let file = repo.0.join(".git/reviews");
        std::fs::write(&file, answers).unwrap();
        let file = file.to_str().unwrap();
        repo.queue(&["run", "--test-cmd", &test, "--reviews", file])
    };
    let none = reviews_of(1, &head, &[]);
    assert_eq!(run(&none).status.code(), Some(3));
    assert_eq!(repo.queued(), [1, 2, 3]);

    // Approved and still queued: no longer said to wait.
    let approved = reviews_of(1, &head, &[("bob", "APPROVED", &head)]);
    assert!(ok(repo.queue(&["status", "--pr", "1"])).contains("Waiting: "));
    assert_eq!(run(&approved).status.code(), Some(3));
    assert!(!ok(repo.queue(&["status", "--pr", "1"])).contains("Waiting: "));

    // Main was only flaky. With all others held, the run starts over.
    assert_eq!(run(&none).status.code(), Some(3));
    std::fs::remove_file(&marker).unwrap();
    ok(run(&none));
    assert_eq!(repo.queued(), [1]);
}
