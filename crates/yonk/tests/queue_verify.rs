//! `yonk queue run --verify-cmd`: an entry of the queue lands only if the
//! command confirms it. Mostly with the Action's `verify.sh`, the real `gh`
//! and a fake GitHub on this machine.
#![cfg(unix)]

#[path = "queue_verify/code_owners.rs"]
mod code_owners;
#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{json, Value};
use test_support::TempDir;

const TOKEN: &str = "ghs_verifyToken123";
const SCRIPT: &str = "bash \"$VERIFY_SH\"";
/// Notes which pull requests it tests.
const TEST: &str = "echo \"tested $YONK_QUEUE_PRS\" >> \"$DIR/tested\"
for pr in $YONK_QUEUE_PRS; do touch \"$DIR/tested-$pr\"; done";

/// What the fake GitHub answers.
struct World {
    /// The pull requests as `verify.sh` asks for them.
    pulls: BTreeMap<u64, Value>,
    /// The branch's rules, and who has which permission; others have none.
    rules: Value,
    can: BTreeMap<&'static str, &'static str>,
    /// Answer everything with this instead.
    refuse: Option<(u16, Value)>,
    /// `refuse`, or this change, counts only once this file is there.
    from: Option<PathBuf>,
    later: Option<(u64, Value)>,
    /// The repository that CODEOWNERS is read from, the files of each pull
    /// request (type of change, name, old name), and whether the token may see
    /// teams.
    origin: PathBuf,
    files: BTreeMap<u64, Vec<(&'static str, String, &'static str)>>,
    hide_teams: bool,
    /// How often it was asked about pull requests.
    asked: usize,
    paths: Vec<String>,
}

impl World {
    fn answer(&mut self, path: &str, query: &str) -> (u16, Value) {
        self.paths.push(path.into());
        let now = self.from.as_ref().map_or(true, |file| file.exists());
        if let (Some(refuse), true) = (&self.refuse, now) {
            return refuse.clone();
        }
        if let Some(rest) = path.strip_prefix("/repos/o/r/") {
            if rest == "rules/branches/main?per_page=100" {
                // An object is an error, as on a plan that has no rules.
                let status = if self.rules.is_object() { 403 } else { 200 };
                return (status, self.rules.clone());
            }
            if let Some(rest) = rest.strip_prefix("pulls/") {
                return (200, self.renamed(rest));
            }
            let login = rest
                .strip_prefix("collaborators/")
                .and_then(|rest| rest.strip_suffix("/permission"))
                .unwrap_or_else(|| panic!("unexpected request: {path}"));
            return match self.can.get(login) {
                Some(permission) => (200, json!({ "permission": permission })),
                None => (404, json!({"message": "Not Found"})),
            };
        }
        assert_eq!(path, "/graphql");
        if !query.contains("fragment entry") {
            return (200, self.about_owners(&serde_json::from_str(query).unwrap()));
        }
        self.asked += 1;
        if let (Some((n, change)), true) = (&self.later, now) {
            merge(self.pulls.get_mut(n).unwrap(), change);
        }
        let mut errors = Vec::new();
        let mut pulls = serde_json::Map::new();
        for rest in query.split("pullRequest(number: ").skip(1) {
            let n: u64 = rest.split(')').next().unwrap().parse().unwrap();
            let pull = self.pulls.get(&n).cloned().unwrap_or(Value::Null);
            if pull.is_null() {
                errors.push(json!({
                    "type": "NOT_FOUND", "path": ["repository", format!("p{n}")],
                    "message": format!("Could not resolve to a PullRequest with the number of {n}."),
                }));
            }
            pulls.insert(format!("p{n}"), pull);
        }
        let mut answer = json!({"data": {"repository": pulls}});
        if !errors.is_empty() {
            answer["errors"] = json!(errors);
        }
        (200, answer)
    }
}

/// Set the fields of `change` in `value`.
fn merge(value: &mut Value, change: &Value) {
    for (name, new) in change.as_object().unwrap() {
        value[name] = new.clone();
    }
}

/// The path of one HTTP request and its body.
fn read_request(stream: &TcpStream) -> Option<(String, String)> {
    let mut r = BufReader::new(stream);
    let mut first = String::new();
    r.read_line(&mut first).ok()?;
    let path = first.split(' ').nth(1)?.to_string();
    let (mut length, mut chunked, mut authorized) = (0, false, false);
    loop {
        let mut line = String::new();
        r.read_line(&mut line).ok().filter(|n| *n > 0)?;
        let line = line.trim_end().to_ascii_lowercase();
        match line.split_once(": ") {
            Some(("authorization", v)) => {
                authorized = v == format!("token {TOKEN}").to_lowercase();
            }
            Some(("content-length", v)) => length = v.parse().unwrap(),
            Some(("transfer-encoding", v)) => chunked = v == "chunked",
            Some(_) => {}
            None => break,
        }
    }
    assert!(authorized, "a request without the token");
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    while chunked {
        let mut line = String::new();
        r.read_line(&mut line).ok()?;
        let size = usize::from_str_radix(line.trim_end(), 16).unwrap();
        let mut chunk = vec![0; size + 2];
        r.read_exact(&mut chunk).ok()?;
        body.extend_from_slice(&chunk[..size]);
        chunked = size > 0;
    }
    Some((path, String::from_utf8(body).unwrap()))
}

fn serve(world: Arc<Mutex<World>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let Some((path, body)) = read_request(&stream) else {
                continue;
            };
            let (status, reply) = world.lock().unwrap().answer(&path, &body);
            let reply = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        }
    });
    url
}

fn text(out: &Output) -> String {
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text + &String::from_utf8_lossy(&out.stderr)
}

/// A clone, its `origin` and the fake GitHub.
struct Fixture {
    tmp: TempDir,
    world: Arc<Mutex<World>>,
    url: String,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let tmp = TempDir::new(&format!("queue-verify-{name}"));
        let world = Arc::new(Mutex::new(World {
            pulls: BTreeMap::new(),
            rules: json!([]),
            can: BTreeMap::from([("ann", "write"), ("bob", "admin"), ("tri", "read")]),
            refuse: None,
            from: None,
            later: None,
            origin: tmp.join("origin.git"),
            files: BTreeMap::new(),
            hide_teams: false,
            asked: 0,
            paths: Vec::new(),
        }));
        let url = serve(Arc::clone(&world));
        std::fs::create_dir(tmp.join("clone")).unwrap();
        let f = Fixture { tmp, world, url };
        f.git(&["init", "-q", "--bare", "-b", "main", "../origin.git"]);
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["remote", "add", "origin", "../origin.git"]);
        f.commit("base.txt");
        f.git(&["push", "-q", "origin", "main"]);
        f
    }

    /// None (skip) without `gh`; GitHub's own runners must have it.
    fn with_gh(name: &str) -> Option<Fixture> {
        if Command::new("gh").arg("--version").output().is_err() {
            let hosted = std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|v| v == "github-hosted");
            assert!(!hosted, "gh is missing on a GitHub runner");
            eprintln!("skipping: gh is not installed");
            return None;
        }
        Some(Fixture::new(name))
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn command(&self, program: &str) -> Command {
        let script = test_support::manifest_dir().join("../../action/queue/verify.sh");
        let mut cmd = Command::new(program);
        cmd.current_dir(self.tmp.join("clone"))
            .env("HOME", self.tmp.path())
            .env("DIR", self.tmp.path())
            .env("VERIFY_SH", script)
            .env("YONK_QUEUE_VERIFY_TOKEN", TOKEN)
            .env("YONK_QUEUE_VERIFY_PAUSE", "0")
            .env("YONK_QUEUE_OUTAGE_WAIT", "0")
            .env("GITHUB_REPOSITORY", "o/r")
            .env("GITHUB_API_URL", &self.url)
            .env("GITHUB_GRAPHQL_URL", format!("{}/graphql", self.url))
            .env("NO_PROXY", "127.0.0.1")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        for name in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "MAIN",
            "LABEL",
            "FORKS",
            "GIT_DIR",
            "GIT_WORK_TREE",
        ] {
            cmd.env_remove(name);
        }
        for who in ["AUTHOR", "COMMITTER"] {
            cmd.env(format!("GIT_{who}_NAME"), "t")
                .env(format!("GIT_{who}_EMAIL"), "t@example.com");
        }
        cmd
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.command("git").args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, file: &str) -> String {
        std::fs::write(self.tmp.join("clone").join(file), "x\n").unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", file]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A commit on main that adds `file`.
    fn head(&self, file: &str) -> String {
        self.git(&["checkout", "-q", "--detach", "origin/main"]);
        self.commit(file)
    }

    fn yonk(&self, args: &[&str]) -> Command {
        let mut cmd = self.command(env!("CARGO_BIN_EXE_yonk"));
        cmd.args(["queue", "--remote", "origin"]).args(args);
        cmd
    }

    fn enqueue(&self, pr: u64, head: &str) {
        let pr = pr.to_string();
        let args = ["enqueue", "--pr", &pr, "--head", head];
        let out = self.yonk(&args).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
    }

    /// Pull request `pr`, which adds `file` and which `ann` labeled, is queued.
    /// Returns its head.
    fn pull(&self, pr: u64, file: &str) -> String {
        let head = self.head(file);
        self.enqueue(pr, &head);
        let pull = json!({
            "number": pr, "state": "OPEN", "headRefOid": head, "baseRefName": "main",
            "isCrossRepository": false, "headRepository": {"id": "R_1"}, "reviewDecision": null,
            "labels": {"nodes": [{"name": "bug"}, {"name": "queue"}]},
            "timelineItems": {"nodes": [event("LabeledEvent", "User", "ann")]},
            "latestOpinionatedReviews": reviews(&[]),
        });
        self.world().pulls.insert(pr, pull);
        head
    }

    /// `yonk queue run` with the Action's script and [`TEST`].
    fn run_with(&self, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
        let args = [&["run", "--verify-cmd", SCRIPT, "--test-cmd", TEST], args].concat();
        let out = self
            .yonk(&args)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let said = text(&out);
        assert!(!said.contains(TOKEN), "{said}");
        (out.status.code(), said)
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        self.run_with(args, &[])
    }

    fn main(&self) -> String {
        self.git(&["ls-remote", "origin", "refs/heads/main"])
    }

    fn on_main(&self, file: &str) -> bool {
        self.git(&["fetch", "-q", "origin"]);
        let files = self.git(&["ls-tree", "--name-only", "origin/main"]);
        files.lines().any(|f| f == file)
    }

    fn queued(&self) -> Vec<u64> {
        let out = self.yonk(&["status", "--json"]).output().unwrap();
        let status: Value = serde_json::from_slice(&out.stdout).unwrap();
        let entries = status["entries"].as_array().unwrap();
        entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect()
    }

    /// The batches that were tested.
    fn tested(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.tmp.join("tested")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }
}

fn event(kind: &str, account: &str, login: &str) -> Value {
    json!({
        "__typename": kind, "label": {"name": "queue"},
        "actor": {"__typename": account, "login": login},
    })
}

fn events(events: &[Value]) -> Value {
    json!({"timelineItems": {"nodes": events}})
}

fn reviews(nodes: &[Value]) -> Value {
    json!({"pageInfo": {"hasPreviousPage": false}, "nodes": nodes})
}

fn review(login: &str, state: &str, commit: &str, can_push: bool) -> Value {
    json!({
        "state": state, "authorCanPushToRepository": can_push,
        "commit": {"oid": commit}, "author": {"login": login},
    })
}

fn rule(parameters: Value) -> Value {
    json!({"type": "pull_request", "parameters": parameters})
}

#[test]
fn a_confirmed_pull_request_lands_and_was_asked_about_twice() {
    let Some(f) = Fixture::with_gh("lands") else {
        return;
    };
    f.pull(1, "one.txt");
    f.pull(2, "two.txt");
    let (code, said) = f.run(&["--quick-cmd", "true"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("landed #1 #2 as "), "{said}");
    // Each alone for the quick check, the batch before the push; what the
    // batch was built from was confirmed by then.
    assert_eq!(f.world().asked, 3, "{:?}", f.world().paths);
}

/// One for each rule, with the words that the server uses too.
#[test]
fn each_rule_sends_back_what_breaks_it() {
    let Some(f) = Fixture::with_gh("rules") else {
        return;
    };
    let main = f.main();
    let good = f.pull(1, "one.txt");
    let pull = f.world().pulls[&1].clone();
    let old = "a".repeat(40);
    let labeled = |account, login| events(&[event("LabeledEvent", account, login)]);
    let approved = |login, commit: &str, can| {
        json!({"latestOpinionatedReviews": reviews(&[review(login, "APPROVED", commit, can)])})
    };
    let two = json!([
        rule(json!({"required_approving_review_count": 1})),
        rule(json!({"required_approving_review_count": 2})),
        {"type": "deletion"},
    ]);
    let one = json!([rule(json!({"required_approving_review_count": 1}))]);
    let fresh = json!([rule(json!({
        "required_approving_review_count": 1, "dismiss_stale_reviews_on_push": true,
    }))]);
    let zero = json!([rule(json!({"required_approving_review_count": 0}))]);
    let objects = json!({"latestOpinionatedReviews": reviews(&[
        review("ann", "APPROVED", &good, true),
        review("bob", "CHANGES_REQUESTED", &old, true),
    ])});
    let none = json!([]);
    for (rules, change, why) in [
        (&none, json!({"state": "MERGED"}), "the pull request is not open"),
        (
            &none,
            json!({"baseRefName": "release"}),
            "the pull request is not for the queue's branch, `main`",
        ),
        (
            &none,
            json!({"headRefOid": old}),
            "the queued commit is not the head of the pull request",
        ),
        (
            &none,
            json!({"isCrossRepository": true}),
            "this queue does not take forks",
        ),
        (
            &none,
            json!({"headRepository": null}),
            "this queue does not take forks",
        ),
        (
            &none,
            json!({"labels": {"nodes": [{"name": "bug"}]}}),
            "the pull request does not have the `queue` label",
        ),
        (
            &none,
            labeled("User", "tri"),
            "\"tri\" added the `queue` label but can't push to the repo",
        ),
        (
            &none,
            labeled("User", "stranger"),
            "\"stranger\" added the `queue` label but can't push to the repo",
        ),
        // An app that has the name of a person who can push.
        (
            &none,
            labeled("Bot", "ann"),
            "\"ann[bot]\" added the `queue` label but can't push to the repo",
        ),
        (
            &none,
            events(&[
                event("LabeledEvent", "User", "ann"),
                event("LabeledEvent", "User", "tri"),
            ]),
            "\"tri\" added the `queue` label but can't push to the repo",
        ),
        (
            &none,
            events(&[]),
            "GitHub does not say who added the `queue` label",
        ),
        (
            &two,
            approved("bob", &good, true),
            "it has 1 of the 2 approvals that `main` requires",
        ),
        (
            &one,
            approved("tri", &good, false),
            "it has 0 of the 1 approvals that `main` requires",
        ),
        (
            &fresh,
            approved("bob", &old, true),
            "it has 0 of the 1 approvals that `main` requires",
        ),
        (&one, objects.clone(), "\"bob\" asked for changes"),
        (&zero, objects.clone(), "\"bob\" asked for changes"),
        (
            &none,
            json!({"reviewDecision": "REVIEW_REQUIRED"}),
            "GitHub says that it still needs a review",
        ),
        (
            &none,
            json!({"reviewDecision": "CHANGES_REQUESTED"}),
            "GitHub says that changes were requested",
        ),
        (
            &json!([rule(json!({"require_code_owner_review": true, "required_reviewers": [{}]}))]),
            json!({}),
            "`main` requires approval by named reviewers, which the queue can't check",
        ),
        (
            &json!([rule(json!({"require_last_push_approval": true}))]),
            json!({}),
            "`main` requires approval by someone who did not push last, \
             which the queue can't check",
        ),
    ] {
        f.enqueue(1, &good);
        {
            let mut world = f.world();
            world.rules = rules.clone();
            let mut pull = pull.clone();
            merge(&mut pull, &change);
            world.pulls.insert(1, pull);
        }
        let (code, said) = f.run(&[]);
        assert_eq!(code, Some(0), "{why}: {said}");
        let want = format!("ejected #1: not confirmed: {why}\n");
        assert!(said.contains(&want), "{want} is not in {said}");
        assert_eq!(f.main(), main, "{why}");
        assert!(f.tested().is_empty(), "{why}: its code ran");
        assert!(f.queued().is_empty(), "{why}");
    }
}

#[test]
fn what_the_rules_allow_lands() {
    let old = "b".repeat(40);
    let labeled = |login| events(&[event("LabeledEvent", "User", login)]);
    let fork = json!({"isCrossRepository": true});
    let approved = |commit: &str| {
        let bob = review("bob", "APPROVED", commit, true);
        // The word of someone who can't push counts neither way.
        let tri = review("tri", "CHANGES_REQUESTED", commit, false);
        json!({"latestOpinionatedReviews": reviews(&[bob, tri]), "reviewDecision": "APPROVED"})
    };
    let one = json!([rule(json!({"required_approving_review_count": 1}))]);
    let free = json!({
        "message": "Upgrade to GitHub Pro or make this repository public to enable this feature.",
    });
    for (name, rules, change, env) in [
        ("free-plan", free, json!({}), &[][..]),
        ("fork", json!([]), fork, &[("FORKS", "true")][..]),
        ("admin", json!([]), labeled("bob"), &[]),
        ("case", json!([]), json!({}), &[("LABEL", "Queue")]),
        ("approved", one, approved(&old), &[]),
    ] {
        let Some(f) = Fixture::with_gh(name) else {
            return;
        };
        f.pull(1, "one.txt");
        {
            let mut world = f.world();
            world.rules = rules;
            merge(world.pulls.get_mut(&1).unwrap(), &change);
        }
        let (code, said) = f.run_with(&[], env);
        assert_eq!(code, Some(0), "{name}: {said}");
        assert!(said.contains("landed #1 as "), "{name}: {said}");
    }
}

/// With each way that the queue lands: serial, a train, with a record, squash.
#[test]
fn a_head_that_moved_between_test_and_push_does_not_land() {
    for args in [
        &[][..],
        &["--parallel", "2", "--max-batch", "1"],
        &["--record"],
        &["--method", "squash"],
    ] {
        let Some(f) = Fixture::with_gh("moved") else {
            return;
        };
        f.pull(1, "one.txt");
        f.pull(2, "two.txt");
        // Confirmed when it was built: it moves while its tests run.
        f.world().from = Some(f.tmp.join("tested-2"));
        f.world().later = Some((2, json!({"headRefOid": "c".repeat(40)})));
        let (code, said) = f.run(args);
        assert_eq!(code, Some(0), "{args:?}: {said}");
        let why = "not confirmed: the queued commit is not the head of the pull request";
        assert!(said.contains(&format!("ejected #2: {why}")), "{args:?}: {said}");
        assert!(said.contains("landed #1 as "), "{args:?}: {said}");
        assert!(f.on_main("one.txt") && !f.on_main("two.txt"), "{args:?}");
        assert!(said.contains(&format!("nothing was pushed: #2: {why}")), "{args:?}: {said}");
        let rebuilt = "a pull request changed before landing; rebuilding";
        assert!(said.contains(rebuilt), "{args:?}: {said}");
    }
}

#[test]
fn a_forged_entry_in_the_ref_never_runs_or_lands() {
    let Some(f) = Fixture::with_gh("forged") else {
        return;
    };
    let labeled = f.pull(1, "one.txt");
    // A commit under a number without a pull request, and one under the
    // number of a pull request that was labeled at another head.
    f.enqueue(99, &f.head("no-pull.txt"));
    f.pull(2, "two.txt");
    f.enqueue(2, &f.head("swapped.txt"));
    let fix = "touch \"$DIR/repaired\"";
    let (code, said) = f.run(&["--quick-cmd", TEST, "--fix-command", fix]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("landed #1 as "), "{said}");
    let missing = "ejected #99: not confirmed: there is no pull request #99 on GitHub";
    assert!(said.contains(missing), "{said}");
    assert!(said.contains("ejected #2: not confirmed: the queued commit"), "{said}");
    assert!(!f.on_main("no-pull.txt") && !f.on_main("swapped.txt"));
    assert!(f.tested().iter().all(|t| t == "tested 1"), "{:?}", f.tested());
    assert!(!f.tmp.join("repaired").exists(), "its code was repaired");
    let out = f.yonk(&["stats", "--json"]).output().unwrap();
    let stats: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(stats.to_string().contains(r#""other":2"#), "{stats}");

    // It is on main already, and its pull request closed: GitHub is not asked.
    f.enqueue(1, &labeled);
    merge(
        f.world().pulls.get_mut(&1).unwrap(),
        &json!({"state": "MERGED"}),
    );
    let (_, said) = f.run(&[]);
    assert!(said.contains("ejected #1: already on main"), "{said}");
}

#[test]
fn a_trial_says_what_would_be_sent_back() {
    let Some(f) = Fixture::with_gh("trial") else {
        return;
    };
    f.pull(1, "one.txt");
    f.enqueue(99, &f.head("no-pull.txt"));
    let main = f.main();
    let (code, said) = f.run(&["--watch-only"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("trial: would land #1 as "), "{said}");
    assert!(said.contains("trial: would send back #99: not confirmed: "), "{said}");
    assert_eq!((f.main(), f.queued()), (main, vec![1, 99]));
}

#[test]
fn an_outage_lands_nothing_and_sends_nobody_back() {
    let limit = json!({"message": "You have exceeded a secondary rate limit"});
    let odd = json!({"data": {"repository": null}, "errors": [{"message": "Something went wrong"}]});
    for (status, reply) in [(502, json!({})), (403, limit), (200, odd), (200, json!("ok"))] {
        for during_the_tests in [false, true] {
            let Some(f) = Fixture::with_gh("outage") else {
                return;
            };
            f.pull(1, "one.txt");
            f.enqueue(99, &f.head("no-pull.txt"));
            let main = f.main();
            // Only what is there while the tests run.
            if during_the_tests {
                f.yonk(&["dequeue", "--pr", "99"]).output().unwrap();
                f.world().from = Some(f.tmp.join("tested"));
            }
            let queued = f.queued();
            f.world().refuse = Some((status, reply.clone()));
            let (code, said) = f.run(&[]);
            assert_eq!(code, Some(4), "{status}, {during_the_tests}: {said}");
            assert!(said.contains("could not be verified (exit code 75)"), "{said}");
            assert!(said.contains("GitHub could not be asked about"), "{said}");
            assert_eq!((f.main(), f.queued()), (main, queued), "{said}");
            assert_eq!(f.tested().is_empty(), !during_the_tests, "{said}");

            f.world().refuse = None;
            let (code, said) = f.run(&[]);
            assert_eq!(code, Some(0), "{said}");
            assert!(said.contains("landed #1 as "), "{said}");
        }
    }
}

#[test]
fn a_token_without_the_permission_stops_the_run() {
    let Some(f) = Fixture::with_gh("permission") else {
        return;
    };
    f.pull(1, "one.txt");
    let main = f.main();
    let message = json!({"message": "Resource not accessible by integration"});
    for status in [401, 403] {
        f.world().refuse = Some((status, message.clone()));
        let (code, said) = f.run(&[]);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains("the token can't read the rules of `main`"), "{said}");
        assert_eq!((f.main(), f.queued()), (main.clone(), vec![1]));
    }
}

/// `yonk queue run` with any command, without GitHub.
fn run_any(f: &Fixture, cmd: &str, args: &[&str]) -> (Option<i32>, String) {
    let args = [&["run", "--verify-cmd", cmd, "--test-cmd", TEST], args].concat();
    let out = f.yonk(&args).output().unwrap();
    (out.status.code(), text(&out))
}

#[test]
fn a_command_that_prints_rubbish_confirms_nothing() {
    let f = Fixture::new("rubbish");
    let head = f.pull(1, "one.txt");
    let main = f.main();
    let other = format!(r#"echo '{{"drop":[{{"pr":2,"head":"{head}","reason":"x"}}]}}'"#);
    for cmd in [
        "true",
        "echo ok",
        "echo '[]'",
        "echo '{}'",
        r#"echo '{"drop":[]}{'"#,
        r#"echo '{"drop":[],"error":"no answer"}'"#,
        r#"echo '{"drop":[]}'; exit 1"#,
        r#"echo '{"drop":[]}'; exit 78"#,
        "no-such-command-here",
        &other,
    ] {
        for args in [&[][..], &["--parallel", "2"]] {
            let (code, said) = run_any(&f, cmd, args);
            assert_eq!(code, Some(2), "{cmd}: {said}");
            assert!(said.contains("nothing lands and nobody is sent back"), "{cmd}: {said}");
            assert_eq!((f.main(), f.queued()), (main.clone(), vec![1]), "{cmd}");
            assert!(f.tested().is_empty(), "{cmd}");
        }
    }
    let (code, said) = run_any(&f, " ", &[]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("`--verify-cmd` is blank"), "{said}");
}

#[test]
fn the_command_gets_the_entries_and_the_token_and_the_tests_do_not() {
    let f = Fixture::new("stdin");
    let head = f.pull(1, "one.txt");
    let cmd = r#"cat > "$DIR/asked"; env > "$DIR/verify-env"; echo '{"drop": []}'"#;
    let args = ["--quick-cmd", "env > \"$DIR/quick-env\""];
    let test = "env > \"$DIR/test-env\"";
    let args = [&["run", "--verify-cmd", cmd, "--test-cmd", test], &args[..]].concat();
    let out = f.yonk(&args).output().unwrap();
    assert!(text(&out).contains("landed #1 as "), "{}", text(&out));
    let read = |name: &str| std::fs::read_to_string(f.tmp.join(name)).unwrap();
    let asked: Value = serde_json::from_str(&read("asked")).unwrap();
    let want = json!({"target": "main", "entries": [{"pr": 1, "head": head}]});
    assert_eq!(asked, want);
    assert!(read("verify-env").contains(TOKEN));
    for name in ["quick-env", "test-env"] {
        assert!(!read(name).contains("VERIFY_TOKEN"), "{name}");
    }
}

/// Without the command the queue is trusted, as before.
#[test]
fn without_a_verify_command_the_queue_is_trusted() {
    let f = Fixture::new("opt-out");
    f.enqueue(99, &f.head("no-pull.txt"));
    let out = f.yonk(&["run", "--test-cmd", "true"]).output().unwrap();
    assert!(text(&out).contains("landed #99 as "), "{}", text(&out));
    assert_eq!(f.world().asked, 0);
}

/// Write `head` into the entry of `pr` in the queue's ref, as anyone who can
/// push can.
fn forge_head(f: &Fixture, pr: u64, head: &str) {
    let queue = f.git(&["ls-remote", "origin", "refs/yonk/queue"]);
    let queue = queue.split_whitespace().next().unwrap();
    f.git(&["fetch", "-q", "origin", "refs/yonk/queue"]);
    let state = f.git(&["cat-file", "blob", &format!("{queue}:queue.json")]);
    let mut state: Value = serde_json::from_str(&state).unwrap();
    let entries = state["entries"].as_array_mut().unwrap();
    let entry = entries.iter_mut().find(|e| e["pr"] == json!(pr)).unwrap();
    entry["head"] = json!(head);
    let file = f.tmp.join("queue.json");
    std::fs::write(&file, serde_json::to_string_pretty(&state).unwrap()).unwrap();
    let blob = f.git(&["hash-object", "-w", file.to_str().unwrap()]);
    let index = f.tmp.join("index");
    let info = format!("100644,{blob},queue.json");
    let tree = f
        .command("git")
        .env("GIT_INDEX_FILE", &index)
        .args(["update-index", "--add", "--cacheinfo", &info])
        .status()
        .and_then(|_| {
            let mut git = f.command("git");
            git.env("GIT_INDEX_FILE", &index).arg("write-tree").output()
        });
    let tree = String::from_utf8(tree.unwrap().stdout).unwrap();
    let commit = f.git(&["commit-tree", tree.trim(), "-p", queue, "-m", "forged"]);
    f.git(&["push", "-q", "origin", &format!("{commit}:refs/yonk/queue")]);
}

/// Whoever can push writes the heads too. Such an entry is sent back, and the
/// one beside it lands.
#[test]
fn a_head_that_is_no_commit_id_is_sent_back() {
    const CONFIRM: &[&str] = &["--verify-cmd", r#"echo '{"drop":[]}'"#];
    let refspec = "+refs/heads/main:refs/heads/evil";
    let option = "--upload-pack=touch x";
    // The last ones: a name git knows, which is no id either, text that is cut
    // inside a letter, and one that the audit log would not take.
    let odd = ["refs/heads/main", "123456789\u{e9}\n::x", " "];
    let mut cases = Vec::new();
    for policy in [true, false] {
        for verify in [&[][..], CONFIRM] {
            cases.extend([refspec, option].map(|head| (policy, head, verify, &[][..])));
        }
    }
    let fix = "touch \"$DIR/fixed\"";
    let recorded = &["--record", "--strict-check", "--fix-command", fix][..];
    cases.extend(odd.map(|head| (true, head, &[][..], recorded)));
    let checked = &["--quick-cmd", "true", "--ci-changes", "send-back"][..];
    cases.push((true, refspec, &[][..], checked));
    cases.push((true, refspec, &[][..], &["--parallel", "2"]));
    cases.push((true, option, &[][..], &["--watch-only"]));

    for (i, (policy, head, verify, more)) in cases.into_iter().enumerate() {
        let case = format!("policy {policy}, {head:?}, {verify:?}, {more:?}");
        let f = Fixture::new(&format!("odd-head-{i}"));
        if policy {
            std::fs::create_dir(f.tmp.join("clone/.yonk")).unwrap();
            let rules = json!({"rules": [
                {"name": "no-secrets", "paths": ["secrets/"], "effect": "deny"}
            ]});
            let file = f.tmp.join("clone/.yonk/policy.json");
            std::fs::write(file, rules.to_string()).unwrap();
            f.commit("policy.txt");
            f.git(&["push", "-q", "origin", "main"]);
        }
        f.pull(1, "one.txt");
        f.pull(2, "two.txt");
        forge_head(&f, 1, head);
        let status = f.yonk(&["status"]).output().unwrap();
        assert!(status.status.success(), "{case}: {}", text(&status));

        let args = [&["run", "--test-cmd", TEST], verify, more].concat();
        let out = f.yonk(&args).output().unwrap();
        let said = text(&out);
        assert_eq!(out.status.code(), Some(0), "{case}: {said}");
        for refs in [&["ls-remote", "origin"][..], &["for-each-ref"]] {
            assert!(!f.git(refs).contains("evil"), "{case}: {said}");
        }
        assert!(!f.tmp.join("clone/x").exists(), "{case}: {said}");
        let trial = more.contains(&"--watch-only");
        let sent_back = if trial { "would send back #1: " } else { "ejected #1: " };
        let line = said.lines().find_map(|l| Some(l.split_once(sent_back)?.1));
        let why = line.unwrap_or_else(|| panic!("{case}: {said}"));
        match verify.is_empty() {
            true => assert!(why.starts_with("head \"") && why.ends_with(" not found"), "{why}"),
            false => assert_eq!(why, "not confirmed: its head is not a full commit id"),
        }
        assert!(!f.tmp.join("fixed").exists(), "{case}: {said}");
        assert_eq!(f.tested(), ["tested 2"], "{case}: {said}");
        assert_eq!((f.on_main("one.txt"), f.on_main("two.txt")), (false, !trial), "{case}: {said}");
        assert_eq!(f.queued(), if trial { vec![1, 2] } else { vec![] }, "{case}");
    }
}
