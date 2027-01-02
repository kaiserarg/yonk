//! `yonk queue run --report-url`: the real `yonk` on a local repository,
//! reporting through the real `curl` to a server on 127.0.0.1 that also plays
//! GitHub's OIDC endpoint. No network.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use test_support::TempDir;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");

/// An address that nothing can listen on: binding port 0 means "any free
/// port". One that was bound, read and closed can be handed out again, to the
/// [`Server`] of the same test too.
const DEAD: &str = "127.0.0.1:0";

#[derive(Clone, Debug)]
struct Request {
    line: String,
    authorization: String,
    body: String,
}

/// What the server does with a report.
#[derive(Clone, Copy)]
enum Answer {
    Status(u16),
    Never,
}

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    fn start(answer: Answer) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let seen = Arc::clone(&seen);
                std::thread::spawn(move || serve(stream, answer, &seen));
            }
        });
        Server { base, requests }
    }

    fn url(&self) -> String {
        format!("{}/reports", self.base)
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    fn reports(&self) -> Vec<Value> {
        let posts = self.requests().into_iter();
        posts
            .filter(|r| r.line.starts_with("POST "))
            .map(|r| serde_json::from_str(&r.body).unwrap())
            .collect()
    }
}

fn serve(stream: TcpStream, answer: Answer, seen: &Mutex<Vec<Request>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let (mut authorization, mut length) = (String::new(), 0);
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).unwrap();
        let Some((name, value)) = header.trim_end().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "authorization" => authorization = value.to_string(),
            "content-length" => length = value.parse().unwrap(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let token = line.starts_with("GET /token?");
    seen.lock().unwrap().push(Request {
        line: line.trim_end().to_string(),
        authorization,
        body: String::from_utf8(body).unwrap(),
    });
    let (status, text) = match (token, answer) {
        (true, _) => (200, r#"{"value":"signed.oidc.token"}"#),
        (false, Answer::Status(status)) => (status, "{}"),
        (false, Answer::Never) => {
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
    };
    let mut stream = stream;
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

/// A repository with `main`, and pull requests as branches off it.
struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let f = Fixture {
            tmp: TempDir::new("queue-report"),
        };
        f.git(&["init", "-q", "-b", "main"]);
        f.commit("base.txt");
        f
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(self.tmp.path())
            .env("HOME", self.tmp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("ACTIONS_ID_TOKEN_REQUEST_URL")
            .env_remove("ACTIONS_ID_TOKEN_REQUEST_TOKEN");
        cmd
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.command("git").args(args).output().unwrap();
        ok(&out).trim().to_string()
    }

    fn commit(&self, file: &str) -> String {
        std::fs::write(self.tmp.join(file), "x\n").unwrap();
        self.git(&["add", file]);
        self.git(&["commit", "-q", "-m", file]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Queue pull request `pr`, which adds the file `<pr>.txt`; its head.
    fn enqueue(&self, pr: u64) -> String {
        self.git(&["checkout", "-q", "-b", &format!("pr{pr}"), "main"]);
        let head = self.commit(&format!("{pr}.txt"));
        self.git(&["checkout", "-q", "main"]);
        let mut cmd = self.command(YONK);
        cmd.args(["queue", "enqueue", "--pr", &pr.to_string(), "--head", &head]);
        ok(&cmd.output().unwrap());
        head
    }

    /// Queue pull request `pr`, which adds `1.txt` with a text of its own.
    fn enqueue_clash(&self, pr: u64) -> String {
        self.git(&["checkout", "-q", "-b", &format!("pr{pr}"), "main"]);
        std::fs::write(self.tmp.join("1.txt"), "another\n").unwrap();
        self.git(&["add", "1.txt"]);
        self.git(&["commit", "-q", "-m", "another"]);
        let head = self.git(&["rev-parse", "HEAD"]);
        self.git(&["checkout", "-q", "main"]);
        let mut cmd = self.command(YONK);
        cmd.args(["queue", "enqueue", "--pr", &pr.to_string(), "--head", &head]);
        ok(&cmd.output().unwrap());
        head
    }

    fn main(&self) -> String {
        self.git(&["rev-parse", "refs/heads/main"])
    }

    /// `queue run` as a job with `id-token: write` would run it.
    fn run(&self, server: &Server, args: &[&str]) -> Output {
        let token_url = format!("{}/token?api-version=2.0", server.base);
        self.command(YONK)
            .args(["queue", "run", "--retries", "0"])
            .args(args)
            .env("ACTIONS_ID_TOKEN_REQUEST_URL", token_url)
            .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "request-token")
            .output()
            .unwrap()
    }
}

#[track_caller]
fn ok(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// The report without its times, which must be within the test's.
fn timeless(mut report: Value, since: u64) -> Value {
    let fields = report.as_object_mut().unwrap();
    let started = fields.remove("started_at").unwrap().as_u64().unwrap();
    let finished = fields.remove("finished_at").unwrap().as_u64().unwrap();
    assert!(since <= started && started <= finished && finished <= now());
    report
}

#[test]
fn nothing_is_sent_without_the_option() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    f.enqueue(1);
    // The test command still gets the job's OIDC variables, as before.
    let test = "test -n \"$ACTIONS_ID_TOKEN_REQUEST_TOKEN\"";
    assert!(ok(&f.run(&server, &["--test-cmd", test])).contains("landed #1"));
    assert!(server.requests().is_empty());
}

#[test]
fn a_landed_batch_is_reported_exactly() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let (one, two) = (f.enqueue(1), f.enqueue(2));
    let since = now();
    let url = server.url();
    // The test commands don't get the right to sign as the job.
    let test = "test -z \"$ACTIONS_ID_TOKEN_REQUEST_TOKEN$ACTIONS_ID_TOKEN_REQUEST_URL\"";
    let out = f.run(&server, &["--test-cmd", test, "--report-url", &url]);
    assert!(ok(&out).contains("landed #1 #2"), "{out:?}");
    assert!(!stderr(&out).contains("warning"), "{out:?}");

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    let audience = url.replace(':', "%3A").replace('/', "%2F");
    assert_eq!(
        requests[0].line,
        format!("GET /token?api-version=2.0&audience={audience} HTTP/1.1")
    );
    assert_eq!(requests[0].authorization, "Bearer request-token");
    assert_eq!(requests[1].line, "POST /reports HTTP/1.1");
    assert_eq!(requests[1].authorization, "Bearer signed.oidc.token");
    assert_eq!(
        timeless(server.reports().remove(0), since),
        json!({
            "version": 1,
            "base": base,
            "candidate": f.main(),
            "result": "landed",
            "pull_requests": [{"number": 1, "head": one}, {"number": 2, "head": two}],
        })
    );
}

#[test]
fn split_and_ejected_batches_are_reported() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let (one, two) = (f.enqueue(1), f.enqueue(2));
    let since = now();
    // PR 2 breaks the tests.
    let out = f.run(
        &server,
        &["--test-cmd", "test ! -e 2.txt", "--report-url", &server.url()],
    );
    ok(&out);
    let reports: Vec<Value> = server
        .reports()
        .into_iter()
        .map(|r| timeless(r, since))
        .collect();
    let results: Vec<&str> = reports.iter().map(|r| r["result"].as_str().unwrap()).collect();
    assert_eq!(results, ["split", "landed", "ejected"], "{out:?}");
    assert_eq!(
        reports[0]["pull_requests"],
        json!([{"number": 1, "head": one}, {"number": 2, "head": two}])
    );
    assert_eq!(reports[0]["base"], json!(base));
    assert!(reports[0]["candidate"].is_string());
    assert_eq!(reports[2]["base"], json!(f.main()));
    assert!(reports[2]["candidate"].is_string());
    assert_eq!(
        reports[2]["pull_requests"],
        json!([{"number": 2, "head": two}])
    );
}

/// In a train the batch built last is not the one that is split: the report
/// must be about the one that is.
#[test]
fn a_train_reports_the_batch_it_is_about() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let heads: Vec<String> = (1..=4).map(|pr| f.enqueue(pr)).collect();
    let since = now();
    // PR 2 breaks the tests; the batch of 3 and 4 is under test on top of it.
    let url = server.url();
    let out = f.run(
        &server,
        &[
            "--parallel",
            "2",
            "--max-batch",
            "2",
            "--test-cmd",
            "test ! -e 2.txt",
            "--report-url",
            &url,
        ],
    );
    ok(&out);
    let reports: Vec<Value> = server
        .reports()
        .into_iter()
        .map(|r| timeless(r, since))
        .collect();
    assert_eq!(reports[0]["result"], "split", "{reports:?}");
    assert_eq!(reports[0]["base"], json!(base));
    assert_eq!(
        reports[0]["pull_requests"],
        json!([{"number": 1, "head": heads[0]}, {"number": 2, "head": heads[1]}])
    );
    let ejected: Vec<&Value> = reports.iter().filter(|r| r["result"] == "ejected").collect();
    assert_eq!(ejected.len(), 1, "{reports:?}");
    assert_eq!(
        ejected[0]["pull_requests"],
        json!([{"number": 2, "head": heads[1]}])
    );
    let last = reports.iter().rfind(|r| r["result"] == "landed").unwrap();
    assert_eq!(last["candidate"], json!(f.main()));
}

#[test]
fn a_held_pull_request_is_reported() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let head = f.enqueue(1);
    let out = f.run(&server, &["--test-cmd", "false", "--report-url", &server.url()]);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let reports = server.reports();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0]["result"], "held");
    assert_eq!(
        reports[0]["pull_requests"],
        json!([{"number": 1, "head": head}])
    );
}

#[test]
fn a_batch_that_main_moved_under_is_reported() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let head = f.enqueue(1);
    // The first test run moves main, so the tested candidate can't land.
    let test = "test -e \"$HOME/moved\" || { touch \"$HOME/moved\" && git update-ref \
                refs/heads/main \"$(git commit-tree -p main -m other 'main^{tree}')\"; }";
    let out = f.run(&server, &["--test-cmd", test, "--report-url", &server.url()]);
    assert!(ok(&out).contains("landed #1"), "{out:?}");
    let reports = server.reports();
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert_eq!(reports[0]["result"], "moved");
    assert_eq!(reports[0]["base"], json!(base));
    assert!(reports[0]["candidate"].is_string());
    assert_eq!(
        reports[0]["pull_requests"],
        json!([{"number": 1, "head": head}])
    );
    assert_eq!(reports[1]["result"], "landed");
    assert_ne!(reports[1]["base"], json!(base));
}

#[test]
fn no_server_can_get_the_dead_address() {
    let taken = TcpListener::bind(DEAD).map(|l| l.local_addr().unwrap().to_string());
    assert_ne!(taken.ok().as_deref(), Some(DEAD));
    assert!(TcpStream::connect(DEAD).is_err());
}

#[test]
fn a_server_that_is_down_or_refuses_changes_nothing() {
    let down = format!("http://{DEAD}/reports");
    let server = Server::start(Answer::Status(500));
    for (url, why) in [(down, "curl failed"), (server.url(), "HTTP 500")] {
        let f = Fixture::new();
        let base = f.main();
        f.enqueue(1);
        let out = f.run(&server, &["--test-cmd", "true", "--report-url", &url]);
        assert!(ok(&out).contains("landed #1"), "{out:?}");
        assert!(stderr(&out).contains(why), "{out:?}");
        assert!(!stderr(&out).contains("signed.oidc.token"), "{out:?}");
        assert_ne!(f.main(), base);
    }
}

#[test]
fn a_server_that_never_answers_is_given_up_after_ten_seconds() {
    let f = Fixture::new();
    let server = Server::start(Answer::Never);
    f.enqueue(1);
    let start = Instant::now();
    let out = f.run(
        &server,
        &["--test-cmd", "true", "--report-url", &server.url()],
    );
    assert!(ok(&out).contains("landed #1"), "{out:?}");
    assert!(stderr(&out).contains("more than 10 seconds"), "{out:?}");
    let took = start.elapsed();
    assert!(took >= Duration::from_secs(9) && took < Duration::from_secs(40));
}

#[test]
fn an_address_without_https_or_a_job_without_a_token_sends_nothing() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    f.enqueue(1);
    let out = f.run(
        &server,
        &["--test-cmd", "true", "--report-url", "http://example.com/x"],
    );
    assert!(ok(&out).contains("landed #1"), "{out:?}");
    assert!(stderr(&out).contains("https://"), "{out:?}");

    f.enqueue(2);
    let mut cmd = f.command(YONK);
    cmd.args(["queue", "run", "--test-cmd", "true", "--report-url"]);
    let out = cmd.arg(server.url()).output().unwrap();
    assert!(ok(&out).contains("landed #2"), "{out:?}");
    assert!(stderr(&out).contains("id-token: write"), "{out:?}");
    assert!(server.requests().is_empty());
}

/// What a real run sends has no field of a trial, byte for byte.
#[test]
fn a_real_run_sends_the_same_bytes_as_before_trials() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let head = f.enqueue(1);
    f.enqueue_clash(2);
    let url = server.url();
    ok(&f.run(&server, &["--test-cmd", "true", "--report-url", &url]));
    let posts: Vec<Request> = server.requests();
    let posts: Vec<&Request> = posts.iter().filter(|r| r.line.starts_with("POST ")).collect();
    assert_eq!(posts.len(), 2, "{posts:?}");
    let report: Value = serde_json::from_str(&posts[0].body).unwrap();
    assert_eq!(
        posts[0].body,
        format!(
            "{{\"version\":1,\"base\":\"{base}\",\"candidate\":\"{}\",\"result\":\"landed\",\
             \"pull_requests\":[{{\"number\":1,\"head\":\"{head}\"}}],\
             \"started_at\":{},\"finished_at\":{}}}",
            f.main(),
            report["started_at"],
            report["finished_at"],
        )
    );
    let sent_back: Value = serde_json::from_str(&posts[1].body).unwrap();
    assert_eq!(sent_back["result"], "ejected");
    assert_eq!(sent_back.as_object().unwrap().len(), 7, "{sent_back}");
}

/// The queue as it is now, which a trial must not change.
fn refs(f: &Fixture) -> String {
    f.git(&["for-each-ref", "refs/heads", "refs/yonk/queue"])
}

#[test]
fn a_trial_reports_what_would_land_and_why_the_others_would_not() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    let one = f.enqueue(1);
    let two = f.enqueue_clash(2);
    let three = f.enqueue(3);
    let (before, since) = (refs(&f), now());
    let url = server.url();
    // The test commands don't get the right to sign as the job here either.
    let test = "echo secret-output; test -z \"$ACTIONS_ID_TOKEN_REQUEST_TOKEN\" && \
                { test ! -e 3.txt || exit 1; }";
    let args = ["--watch-only", "--max-batch", "1", "--test-cmd", test, "--report-url", &url];
    let out = f.run(&server, &args);
    let said = ok(&out);
    assert!(said.contains("trial: would land #1 as"), "{out:?}");
    assert!(!stderr(&out).contains("yonk: warning"), "{out:?}");
    assert_eq!(refs(&f), before);

    let mut reports: Vec<Value> = server
        .reports()
        .into_iter()
        .map(|r| timeless(r, since))
        .collect();
    assert_eq!(reports.len(), 3, "{reports:?}");
    // The merge that would have landed is what the next batch is built on.
    let landed = reports[0]["candidate"].clone();
    let tested = reports[2].as_object_mut().unwrap().remove("candidate");
    assert!(tested.is_some_and(|c| c.is_string()));
    assert_eq!(
        reports,
        [
            json!({
                "version": 1, "base": base, "candidate": landed, "result": "landed",
                "pull_requests": [{"number": 1, "head": one}], "watch_only": true,
            }),
            json!({
                "version": 1, "base": landed, "candidate": null, "result": "ejected",
                "pull_requests": [{"number": 2, "head": two}], "watch_only": true,
                "reason": "conflict", "clashes_with": [1],
            }),
            json!({
                "version": 1, "base": landed, "result": "ejected",
                "pull_requests": [{"number": 3, "head": three}], "watch_only": true,
                "reason": "tests",
            }),
        ]
    );
    // No file, branch or output, whatever the reasons quote.
    for post in server.requests() {
        for word in [".txt", "pr1", "pr2", "pr3", "secret", "refs/"] {
            assert!(!post.body.contains(word), "{word}: {}", post.body);
        }
    }
}

#[test]
fn a_trial_reports_a_split_and_a_held_pull_request() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    f.enqueue(1);
    f.enqueue(2);
    let url = server.url();
    let args = ["--watch-only", "--test-cmd", "test ! -e 2.txt", "--report-url", &url];
    ok(&f.run(&server, &args));
    let results = |from: usize| -> Vec<Value> {
        let reports = server.reports().split_off(from);
        assert!(reports.iter().all(|r| r["watch_only"] == true), "{reports:?}");
        reports.into_iter().map(|r| r["result"].clone()).collect()
    };
    assert_eq!(results(0), ["split", "landed", "ejected"]);

    // Main itself fails.
    let args = ["--watch-only", "--test-cmd", "false", "--report-url", &url];
    let out = f.run(&server, &args);
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    let after = results(3);
    assert!(after.contains(&json!("held")), "{after:?}");
    assert!(!after.contains(&json!("ejected")), "{after:?}");
}

#[test]
fn a_trial_goes_on_without_its_server() {
    let down = format!("http://{DEAD}/reports");
    let server = Server::start(Answer::Status(500));
    let f = Fixture::new();
    f.enqueue(1);
    f.enqueue_clash(2);
    let before = refs(&f);
    let quiet = f.run(&server, &["--watch-only", "--test-cmd", "true"]);
    for (url, why) in [(down, "curl failed"), (server.url(), "HTTP 500")] {
        let args = ["--watch-only", "--test-cmd", "true", "--report-url", &url];
        let out = f.run(&server, &args);
        // One warning for each result, and else the same as without a server.
        // Merge commits have the time in their ids.
        let verdicts = |out: &Output| -> Vec<String> {
            let said = ok(out);
            let lines = said.lines();
            lines.map(|l| l.split(" as ").next().unwrap().to_string()).collect()
        };
        assert_eq!(verdicts(&out), verdicts(&quiet));
        assert_eq!(stderr(&out).matches(why).count(), 2, "{out:?}");
        assert_eq!(refs(&f), before);
    }
}

/// HTTP 409: the server has no trial of this repository that is running.
#[test]
fn a_trial_that_is_over_is_one_plain_line() {
    let server = Server::start(Answer::Status(409));
    let f = Fixture::new();
    f.enqueue(1);
    f.enqueue_clash(2);
    let url = server.url();
    let args = ["--watch-only", "--test-cmd", "true", "--report-url", &url];
    let out = f.run(&server, &args);
    let said = ok(&out);
    assert_eq!(said.matches("has no running trial").count(), 1, "{out:?}");
    assert!(said.lines().all(|l| l.starts_with("trial: ")), "{out:?}");
    assert!(said.contains("trial: would send back #2"), "{out:?}");
    assert!(!stderr(&out).contains("yonk: warning"), "{out:?}");
    // It isn't asked again in this run.
    assert_eq!(server.reports().len(), 1);

    // For a real batch the same answer is a failure.
    let out = f.run(&server, &["--test-cmd", "true", "--report-url", &url]);
    ok(&out);
    assert_eq!(stderr(&out).matches("HTTP 409").count(), 2, "{out:?}");
}

/// Where [`a_program_that_is_told`] writes what it is told; also its switch.
const TOLD: &str = "YONK_TEST_TOLD";
/// The `queue run` arguments it runs, one to a line.
const TOLD_ARGS: &str = "YONK_TEST_ARGS";

/// Not a test of its own: [`Fixture::told`] runs it as a program that embeds
/// the queue and gave a function to `tell_with`.
#[test]
fn a_program_that_is_told() {
    if std::env::var_os(TOLD).is_none() {
        return;
    }
    yonk::tell_with(note_of);
    let args = std::env::var(TOLD_ARGS).unwrap();
    let args = ["queue", "run", "--retries", "0"]
        .into_iter()
        .chain(args.lines());
    let args = yonk::queue_command().get_matches_from(args);
    let ran = yonk::builtin_queue(&yonk::Call {
        args: &args,
        dry_run: false,
    });
    std::process::exit(if ran.is_ok() { 0 } else { 2 });
}

/// Write down what is told, and answer as `YONK_TEST_ANSWER` says.
fn note_of(told: &yonk::Told<'_>) -> yonk::anyhow::Result<Option<yonk::Note>> {
    let line = match told {
        yonk::Told::TestRun(run) => json!({
            "base": run.base, "candidate": run.candidate, "prs": run.prs,
            "end": format!("{:?}", run.end), "millis": run.took.as_millis() as u64,
        }),
        yonk::Told::Step {
            result,
            base,
            candidate,
            prs,
        } => json!({"step": result, "base": base, "candidate": candidate, "prs": prs}),
    };
    let path = std::env::var_os(TOLD).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{line}")?;
    let segment = match std::env::var("YONK_TEST_ANSWER").as_deref() {
        Ok("fail") => yonk::anyhow::bail!("no note today"),
        Ok("nothing") => return Ok(None),
        Ok(segment) => segment.to_string(),
        Err(_) => "notes".to_string(),
    };
    Ok(Some(yonk::Note {
        segment,
        body: line.to_string(),
    }))
}

impl Fixture {
    /// [`Fixture::run`] in a program that is told: its output, and what it was
    /// told.
    fn told(&self, server: &Server, answer: &str, args: &[&str]) -> (Output, Vec<Value>) {
        let log = self.tmp.join(".git/told");
        let _ = std::fs::remove_file(&log);
        let token_url = format!("{}/token?api-version=2.0", server.base);
        let this = std::env::current_exe().unwrap();
        let name = concat!(module_path!(), "::a_program_that_is_told");
        let name = name.split_once("::").unwrap().1;
        let out = self
            .command(this.to_str().unwrap())
            .args([name, "--exact", "--nocapture"])
            .env(TOLD, &log)
            .env(TOLD_ARGS, args.join("\n"))
            .env("YONK_TEST_ANSWER", answer)
            .env("ACTIONS_ID_TOKEN_REQUEST_URL", token_url)
            .env("ACTIONS_ID_TOKEN_REQUEST_TOKEN", "request-token")
            .output()
            .unwrap();
        let told = std::fs::read_to_string(log).unwrap_or_default();
        let told = told.lines().map(|l| serde_json::from_str(l).unwrap());
        (out, told.collect())
    }
}

/// What was told, in short: a step's word or a run's end, and the PRs.
fn gist(told: &[Value]) -> Vec<String> {
    told.iter()
        .map(|t| {
            let what = t["step"].as_str().or(t["end"].as_str()).unwrap();
            format!("{what} {}", t["prs"])
        })
        .collect()
}

#[test]
fn a_program_is_told_of_each_test_run_and_step_and_its_notes_are_posted() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    let base = f.main();
    f.enqueue(1);
    f.enqueue(2);
    let url = format!("{}/api/batches", server.base);
    let test = "test -z \"$ACTIONS_ID_TOKEN_REQUEST_TOKEN\"";
    let args = ["--test-cmd", test, "--report-url", &url];
    let (out, told) = f.told(&server, "runs", &args);
    assert!(out.status.success(), "{out:?}");
    assert!(!stderr(&out).contains("warning"), "{out:?}");
    assert_eq!(gist(&told), ["Passed [1,2]", "landed [1,2]"]);
    for t in &told {
        assert_eq!(t["base"], base.as_str());
        assert_eq!(t["candidate"], f.main().as_str());
    }

    let requests = server.requests();
    let posted: Vec<&str> = requests
        .iter()
        .filter(|r| r.line.starts_with("POST "))
        .map(|r| r.line.as_str())
        .collect();
    assert_eq!(
        posted,
        [
            "POST /api/runs HTTP/1.1",
            "POST /api/batches HTTP/1.1",
            "POST /api/runs HTTP/1.1",
        ]
    );
    // Each token is asked for the report address.
    let audience = url.replace(':', "%3A").replace('/', "%2F");
    for get in requests.iter().filter(|r| r.line.starts_with("GET ")) {
        assert!(get.line.contains(&format!("audience={audience} ")), "{get:?}");
    }
    assert_eq!(server.reports()[0], told[0]);
}

#[test]
fn a_program_is_told_of_failed_runs_and_of_main_alone() {
    for parallel in ["1", "3"] {
        let f = Fixture::new();
        let server = Server::start(Answer::Status(200));
        let base = f.main();
        f.enqueue(1);
        let args = ["--parallel", parallel, "--max-batch", "1", "--test-cmd", "false"];
        let (out, told) = f.told(&server, "nothing", &args);
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        // Main fails too, so the PR is held.
        assert_eq!(
            gist(&told),
            ["Failed [1]", "Failed []", "held [1]"],
            "{parallel}: {out:?}"
        );
        assert_eq!(told[1]["base"], base.as_str());
        assert_eq!(told[1]["candidate"], Value::Null);
        // No report address: nothing is posted.
        assert!(server.requests().is_empty());
    }
}

#[test]
fn a_program_is_told_of_the_runs_of_a_train_that_are_cancelled() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    f.enqueue(1);
    f.enqueue(2);
    // #1 fails at once, while #2 on top of it is still being tested.
    let test = "if test -e 1.txt && test -e 2.txt; then sleep 30; else test ! -e 1.txt; fi";
    let args = ["--parallel", "2", "--max-batch", "1", "--test-cmd", test];
    let (out, told) = f.told(&server, "nothing", &args);
    assert!(out.status.success(), "{out:?}");
    let gist = gist(&told);
    assert_eq!(gist[0], "Failed [1]", "{gist:?} {out:?}");
    assert!(gist.contains(&"Cancelled [2]".to_string()), "{gist:?}");
    assert!(gist.contains(&"ejected [1]".to_string()), "{gist:?}");
    assert_eq!(gist.last().unwrap(), "landed [2]", "{gist:?}");
}

#[test]
fn a_program_is_told_of_runs_that_could_not_test() {
    for parallel in ["1", "2"] {
        let f = Fixture::new();
        let server = Server::start(Answer::Status(200));
        f.enqueue(1);
        // Set up wrong: nobody is sent back.
        let args = ["--parallel", parallel, "--test-cmd", "exit 78"];
        let (out, told) = f.told(&server, "nothing", &args);
        assert!(!out.status.success(), "{out:?}");
        assert_eq!(
            gist(&told),
            ["Untested [1]", "error [1]"],
            "{parallel}: {out:?}"
        );
    }
}

#[test]
fn a_program_that_fails_or_asks_for_a_bad_address_changes_nothing() {
    for (answer, warning) in [
        ("fail", "no note today"),
        ("../x", "not delivered"),
        ("nothing", ""),
    ] {
        let f = Fixture::new();
        let server = Server::start(Answer::Status(200));
        f.enqueue(1);
        let url = server.url();
        let args = ["--test-cmd", "true", "--report-url", &url];
        let (out, told) = f.told(&server, answer, &args);
        assert!(ok(&out).contains("landed #1"), "{out:?}");
        assert_eq!(gist(&told), ["Passed [1]", "landed [1]"]);
        let warned = stderr(&out).matches("yonk: warning").count();
        assert_eq!(warned, if warning.is_empty() { 0 } else { 2 }, "{out:?}");
        assert!(stderr(&out).contains(warning), "{out:?}");
        assert_eq!(server.reports().len(), 1, "only the batch report");
    }
}

#[test]
fn a_trial_tells_the_program_and_posts_no_note() {
    let f = Fixture::new();
    let server = Server::start(Answer::Status(200));
    f.enqueue(1);
    let url = server.url();
    let args = ["--watch-only", "--test-cmd", "true", "--report-url", &url];
    let (out, told) = f.told(&server, "notes", &args);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(gist(&told), ["Passed [1]", "landed [1]"]);
    assert_eq!(server.reports().len(), 1, "only the batch report");
}
