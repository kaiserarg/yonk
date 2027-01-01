//! `yonk queue run --method squash`: one commit per pull request on main, the
//! tests run on exactly what lands, and the files are those of `--method
//! merge`, also for a pull request that builds on a squashed one.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::{Command, Output};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const VERSION: &str = env!("CARGO_PKG_VERSION");

const BASE: &str = "def one():\n    return 1\n\n\ndef two():\n    return 2\n\n\n\
                    def three():\n    return 3\n";

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ann")
        .env("GIT_AUTHOR_EMAIL", "ann@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_AGENT")
        .env_remove("YONK_AGENT_ID")
}

/// A repository with `m.py` on `main`, checked out on a scratch branch so the
/// queue can move `main`. The tests append the tree and commit they ran on to
/// `log`.
struct Repo {
    tmp: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let tmp = TempDir::new("queue-squash");
        std::fs::create_dir(tmp.join("repo")).unwrap();
        let repo = Repo { tmp };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.commit("m.py", BASE, "init");
        repo.git(&["checkout", "-q", "-b", "scratch"]);
        repo
    }

    fn dir(&self) -> PathBuf {
        self.tmp.join("repo")
    }

    fn git(&self, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        let out = hermetic(cmd.arg("-C").arg(self.dir()).args(args))
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .trim_end()
            .to_string()
    }

    fn read(&self, rev: &str) -> String {
        self.git(&["show", &format!("{rev}:m.py")]) + "\n"
    }

    fn commit(&self, file: &str, text: &str, message: &str) -> String {
        std::fs::write(self.dir().join(file), text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A commit on `from` that replaces each `(old, new)` in `m.py`.
    fn branch(&self, from: &str, changes: &[(&str, &str)], message: &str) -> String {
        self.git(&["checkout", "-q", "--detach", from]);
        let mut text = self.read("HEAD");
        for (old, new) in changes {
            assert!(text.contains(old), "{old} is not in {text}");
            text = text.replace(old, new);
        }
        let head = self.commit("m.py", &text, message);
        self.git(&["checkout", "-q", "scratch"]);
        head
    }

    fn yonk(&self, args: &[&str]) -> Output {
        let mut cmd = Command::new(YONK);
        hermetic(cmd.arg("queue").arg("-C").arg(self.dir()).args(args))
            .env("HOME", self.tmp.path())
            .output()
            .expect("yonk runs")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.yonk(args);
        assert!(out.status.success(), "yonk {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn enqueue(&self, pr: u64, head: &str, title: &str) {
        let pr = pr.to_string();
        self.ok(&["enqueue", "--pr", &pr, "--head", head, "--title", title]);
    }

    fn log(&self) -> PathBuf {
        self.tmp.join("log")
    }

    /// A test command that records what it ran on, then does `more`.
    fn test_cmd(&self, more: &str) -> String {
        format!(
            "git rev-parse HEAD 'HEAD^{{tree}}' | tr '\\n' ' ' >>'{log}'; \
             echo >>'{log}'; {more}",
            log = self.log().display()
        )
    }

    fn run(&self, method: &str, more: &str) -> String {
        let cmd = self.test_cmd(more);
        self.ok(&["run", "--method", method, "--test-cmd", &cmd])
    }

    /// The commit and tree of the last test run.
    fn tested(&self) -> (String, String) {
        let log = std::fs::read_to_string(self.log()).unwrap();
        let mut words = log.lines().last().unwrap().split_whitespace();
        (words.next().unwrap().into(), words.next().unwrap().into())
    }

    /// Main is exactly the commit and tree that were tested last.
    fn assert_main_was_tested(&self) {
        let main = self.git(&["rev-parse", "main", "main^{tree}"]);
        let (commit, tree) = self.tested();
        assert_eq!(main, format!("{commit}\n{tree}"));
    }

    /// Main's subjects after `init`, oldest first; every commit has one parent.
    fn subjects(&self) -> Vec<String> {
        let log = self.git(&["log", "--reverse", "--format=%p|%s", "main"]);
        log.lines()
            .skip(1)
            .map(|line| {
                let (parents, subject) = line.split_once('|').unwrap();
                assert_eq!(parents.split(' ').count(), 1, "{subject} is a merge");
                subject.to_string()
            })
            .collect()
    }
}

#[test]
fn a_batch_of_three_keeps_all_changes_and_lands_the_tested_tree() {
    let r = Repo::new();
    let one = r.branch("main", &[("return 1", "return 10")], "first of one");
    r.git(&["checkout", "-q", "--detach", &one]);
    std::fs::write(r.dir().join("extra.py"), "X = 1\n").unwrap();
    r.git(&["add", "-A"]);
    r.git(&[
        "commit",
        "-q",
        "--author=Bob <bob@example.com>",
        "-m",
        "more\n\nCo-authored-by: Cy <cy@example.com>\nCo-authored-by: Ann <ANN@example.com>",
    ]);
    let one = r.git(&["rev-parse", "HEAD"]);
    let two = r.branch("main", &[("return 2", "return 20")], "two");
    let three = r.branch("main", &[("return 3", "return 30")], "three");
    r.enqueue(1, &one, "Change one");
    r.enqueue(2, &two, "  Change\ttwo (#2) ");
    r.ok(&["enqueue", "--pr", "3", "--head", &three]);
    let out = r.run("squash", "true");
    assert!(out.contains("landed #1 #2 #3"), "{out}");

    r.assert_main_was_tested();
    assert_eq!(
        r.subjects(),
        ["Change one (#1)", "Change two (#2)", "three (#3)"]
    );
    let want = BASE
        .replace("return 1", "return 10")
        .replace("return 2", "return 20")
        .replace("return 3", "return 30");
    assert_eq!(r.read("main"), want);
    // Each commit changes what its PR changed, and nothing else.
    for (commit, line) in [("main~2", "10"), ("main~1", "20"), ("main", "30")] {
        let diff = r.git(&["diff", &format!("{commit}^"), commit, "--", "m.py"]);
        let added: Vec<&str> = diff
            .lines()
            .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
            .collect();
        assert_eq!(added, [format!("+    return {line}")], "{commit}");
    }
    let message = r.git(&["log", "-1", "--format=%an <%ae>%n%B", "main~2"]);
    assert_eq!(
        message,
        format!(
            "Ann <ann@example.com>\nChange one (#1)\n\n\
             Co-authored-by: Bob <bob@example.com>\n\
             Co-authored-by: Cy <cy@example.com>\n\
             Yonk-Version: {VERSION}\nYonk-Queue: #1 {one}"
        )
    );

    // Every PR is still named, by `wait` (the comment) and by `stats`.
    for pr in ["1", "2", "3"] {
        let out = r.ok(&["wait", "--pr", pr, "--timeout", "5"]);
        assert!(out.contains(&format!("landed #{pr} as ")), "{out}");
    }
    let stats = r.ok(&["stats", "--json"]);
    let stats: serde_json::Value = serde_json::from_str(&stats).unwrap();
    assert_eq!(stats["landed"]["pull_requests"], 3);

    // Queued again with the same head, it is not landed twice.
    r.enqueue(1, &one, "Change one");
    let out = r.run("squash", "true");
    assert!(out.contains("ejected #1: already on main"), "{out}");
}

/// Both methods say which Yonk built each commit, in a trailer that Git reads,
/// and the state says the same. Nothing in a pull request can add another.
#[test]
fn each_landing_says_which_yonk_built_it() {
    let out = Command::new(YONK).arg("--version").output().unwrap();
    assert_eq!(out.stdout, format!("yonk {VERSION}\n").into_bytes());
    for method in ["merge", "squash"] {
        let r = Repo::new();
        let fake = "Yonk-Version: 9.9.9\n\nYonk-Version: 9.9.9";
        let one = r.branch("main", &[("return 1", "return 10")], fake);
        let two = r.branch("main", &[("return 2", "return 20")], "two");
        r.enqueue(1, &one, "Add it\n\nYonk-Version: 9.9.9\nYonk-Queue: #8 x");
        r.enqueue(2, &two, "Yonk-Version: 9.9.9");
        r.run(method, "true");
        for (commit, pr, head) in [("main~1", 1, &one), ("main", 2, &two)] {
            let message = r.tmp.join("message");
            std::fs::write(&message, r.git(&["log", "-1", "--format=%B", commit])).unwrap();
            let file = message.to_str().unwrap();
            let trailers = r.git(&["interpret-trailers", "--parse", file]);
            let mut want = format!("Yonk-Version: {VERSION}");
            if method == "squash" {
                want.push_str(&format!("\nYonk-Queue: #{pr} {head}"));
            }
            assert_eq!(trailers, want, "{method} {commit}");
        }
        // The command of the guide.
        let grep = format!("Yonk-Version: {VERSION}");
        let found = r.git(&["log", "--first-parent", "--grep", &grep, "--format=%H", "main"]);
        assert_eq!(found, r.git(&["rev-list", "--first-parent", "-2", "main"]));

        let state = r.git(&["show", "refs/yonk/queue:queue.json"]);
        let state: serde_json::Value = serde_json::from_str(&state).unwrap();
        assert_eq!(state["version"], 1);
        assert_eq!(state["log"][0]["yonk_version"], VERSION);
        let status: serde_json::Value =
            serde_json::from_str(&r.ok(&["status", "--json"])).unwrap();
        assert_eq!(status["log"], state["log"]);
        // One version: nothing to tell apart.
        assert!(!r.ok(&["stats"]).contains("built by"));
    }
}

#[test]
fn main_moving_during_the_tests_is_not_overwritten() {
    let r = Repo::new();
    let one = r.branch("main", &[("return 1", "return 10")], "one");
    let two = r.branch("main", &[("return 2", "return 20")], "two");
    let other = r.branch("main", &[("return 3", "return 30")], "outside");
    r.enqueue(1, &one, "One");
    r.enqueue(2, &two, "Two");
    let marker = r.tmp.join("moved");
    let push = format!(
        "[ -e '{m}' ] || {{ touch '{m}'; git update-ref refs/heads/main {other}; }}",
        m = marker.display()
    );
    let out = r.run("squash", &push);
    assert!(out.contains("main moved before landing"), "{out}");
    r.assert_main_was_tested();
    assert_eq!(r.subjects(), ["outside", "One (#1)", "Two (#2)"]);
    for line in ["return 10", "return 20", "return 30"] {
        assert!(r.read("main").contains(line), "{line}");
    }
}

#[test]
fn a_split_batch_lands_the_good_ones_as_single_commits() {
    let r = Repo::new();
    let one = r.branch("main", &[("return 1", "return 10")], "one");
    let bad = r.branch("main", &[("return 2", "return 666")], "bad");
    let three = r.branch("main", &[("return 3", "return 30")], "three");
    r.enqueue(1, &one, "One");
    r.enqueue(2, &bad, "Bad");
    r.enqueue(3, &three, "Three");
    let out = r.run("squash", "! grep -q 666 m.py");
    assert!(out.contains("bisecting"), "{out}");
    assert!(out.contains("ejected #2"), "{out}");
    assert_eq!(r.subjects(), ["One (#1)", "Three (#3)"]);
    let want = BASE
        .replace("return 1", "return 10")
        .replace("return 3", "return 30");
    assert_eq!(r.read("main"), want);
    r.assert_main_was_tested();
}

/// A PR that builds on one that landed squashed: main doesn't have the commits
/// they share, and a plain three-way merge would lose what the second one
/// undid. Both methods must give the same files.
#[test]
fn a_pr_built_on_a_squashed_one_merges_as_with_merge_commits() {
    // What the second PR does on top of the first, which sets one() to 10.
    let cases: [&[(&str, &str)]; 3] = [
        // Undoes it.
        &[("return 10", "return 1"), ("return 2", "return 20")],
        // Changes it again.
        &[("return 10", "return 11")],
        // Builds beside it.
        &[("return 3", "return 30")],
    ];
    for (case, second) in cases.iter().enumerate() {
        // Landed before the second is built, and in one run with it.
        for apart in [true, false] {
            let trees: Vec<String> = ["merge", "squash"]
                .iter()
                .map(|method| {
                    let r = Repo::new();
                    let one = r.branch("main", &[("return 1", "return 10")], "one");
                    let two = r.branch(&one, second, "two");
                    r.enqueue(1, &one, "One");
                    if apart {
                        r.run(method, "true");
                    }
                    r.enqueue(2, &two, "Two");
                    let out = r.run(method, "true");
                    assert!(out.contains("landed"), "case {case} {method}: {out}");
                    r.assert_main_was_tested();
                    assert_eq!(r.read("main"), r.read(&two), "case {case} {method}");
                    r.git(&["rev-parse", "main^{tree}"])
                })
                .collect();
            assert_eq!(trees[0], trees[1], "case {case}, apart: {apart}");
        }
    }
}

/// The first landed squashed, and the next run uses merge commits.
#[test]
fn changing_the_method_keeps_what_a_stacked_pr_undid() {
    let r = Repo::new();
    let one = r.branch("main", &[("return 1", "return 10")], "one");
    let two = r.branch(&one, &[("return 10", "return 1")], "undo");
    r.enqueue(1, &one, "One");
    r.run("squash", "true");
    r.enqueue(2, &two, "Undo");
    r.run("merge", "true");
    assert_eq!(r.read("main"), BASE);
}
