//! The queue Action's comment script (`action/queue/comment.sh`), run with the
//! real `gh` against a fake GitHub GraphQL API on 127.0.0.1 (never the real
//! one): one comment per PR, updated in place, the queue label removed when a
//! PR is sent back, and exit 0 whatever GitHub answers.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use test_support::TempDir;

const MARKER: &str = "<!-- yonk-queue-comment -->";
/// The line above the text of every comment.
const LOGO: &str = "<img src=\"https://raw.githubusercontent.com/kaiserarg/yonk/main/docs/social/icon.png\" \
                    width=\"20\" height=\"20\" align=\"top\" alt=\"\"> **yonk**";

/// The comment that `text` becomes.
fn comment(text: &str) -> String {
    format!("{MARKER}\n{LOGO}\n\n{text}")
}
const TOKEN: &str = "ghs_secretToken123";

struct Comment {
    id: String,
    body: String,
    ours: bool,
}

/// An answer to give instead of the real one.
#[derive(Clone)]
struct Failure {
    /// Fail requests whose JSON contains this.
    on: &'static str,
    status: u16,
    body: Value,
}

#[derive(Default)]
struct State {
    comments: Vec<Comment>,
    labels: Vec<String>,
    failure: Option<Failure>,
    /// `read`, `add`, `update` and `unlabel`, in order.
    calls: Vec<&'static str>,
    auth: Vec<String>,
}

impl State {
    fn answer(&mut self, request: &Value) -> (u16, Value) {
        let query = request["query"].as_str().expect("a query");
        let vars = &request["variables"];
        let call = [
            ("addComment", "add"),
            ("updateIssueComment", "update"),
            ("removeLabelsFromLabelable", "unlabel"),
            ("pullRequest(", "read"),
        ]
        .iter()
        .find(|(field, _)| query.contains(field))
        .unwrap_or_else(|| panic!("unknown query: {query}"))
        .1;
        self.calls.push(call);
        if let Some(f) = self.failure.as_ref().filter(|f| request.to_string().contains(f.on)) {
            return (f.status, f.body.clone());
        }
        let text = |v: &Value| v.as_str().expect("a string").to_string();
        let data = match call {
            "add" => {
                assert_eq!(vars["id"], "PR_7");
                self.comments.push(Comment {
                    id: format!("IC_{}", self.comments.len()),
                    body: text(&vars["body"]),
                    ours: true,
                });
                json!({"addComment": {"clientMutationId": null}})
            }
            "update" => {
                let id = text(&vars["id"]);
                let c = self.comments.iter_mut().find(|c| c.id == id).unwrap();
                assert!(c.ours, "edited somebody else's comment");
                c.body = text(&vars["body"]);
                json!({"updateIssueComment": {"clientMutationId": null}})
            }
            "unlabel" => {
                assert_eq!(vars["id"], "PR_7");
                let ids: Vec<String> = vars["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(text)
                    .collect();
                self.labels.retain(|l| !ids.contains(&format!("LA_{l}")));
                json!({"removeLabelsFromLabelable": {"clientMutationId": null}})
            }
            _ => {
                assert_eq!((&vars["owner"], &vars["name"]), (&json!("o"), &json!("r")));
                assert_eq!(vars["pr"], 7);
                let from: usize = vars["cursor"].as_str().map_or(0, |c| c.parse().unwrap());
                let to = self.comments.len().min(from + 100);
                let nodes: Vec<Value> = self.comments[from..to]
                    .iter()
                    .map(|c| json!({"id": c.id, "body": c.body, "viewerDidAuthor": c.ours}))
                    .collect();
                let labels: Vec<Value> = self
                    .labels
                    .iter()
                    .map(|l| json!({"id": format!("LA_{l}"), "name": l}))
                    .collect();
                json!({"repository": {"pullRequest": {
                    "id": "PR_7",
                    "labels": {"nodes": labels},
                    "comments": {"nodes": nodes, "pageInfo": {
                        "hasNextPage": to < self.comments.len(),
                        "endCursor": to.to_string(),
                    }},
                }}})
            }
        };
        (200, json!({ "data": data }))
    }
}

/// Reads one request, with a chunked body or a counted one: (token, body).
fn read_request(stream: &TcpStream) -> Option<(String, Value)> {
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    let (mut auth, mut length, mut chunked) = (String::new(), 0, false);
    r.read_line(&mut line).ok().filter(|n| *n > 0)?;
    assert!(line.starts_with("POST /graphql "), "{line}");
    loop {
        line.clear();
        r.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        match name.to_ascii_lowercase().as_str() {
            "authorization" => auth = value.to_string(),
            "content-length" => length = value.parse().unwrap(),
            "transfer-encoding" => chunked = value == "chunked",
            _ => {}
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            line.clear();
            r.read_line(&mut line).ok()?;
            let size = usize::from_str_radix(line.trim_end(), 16).unwrap();
            let mut chunk = vec![0; size + 2];
            r.read_exact(&mut chunk).ok()?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    } else {
        body.resize(length, 0);
        r.read_exact(&mut body).ok()?;
    }
    Some((auth, serde_json::from_slice(&body).expect("valid JSON")))
}

/// Where a program is on PATH.
fn which(tool: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(tool))
        .find(|p| p.is_file())
}

struct Fixture {
    dir: TempDir,
    url: String,
    state: Arc<Mutex<State>>,
}

impl Fixture {
    /// None (skip) without `gh`; GitHub's own runners must have it.
    fn new(tag: &str) -> Option<Fixture> {
        let (Some(gh), Some(bash)) = (which("gh"), which("bash")) else {
            let hosted = std::env::var("RUNNER_ENVIRONMENT").is_ok_and(|v| v == "github-hosted");
            assert!(!hosted, "gh is missing on a GitHub runner");
            eprintln!("skipping: gh or bash is not installed");
            return None;
        };
        let dir = TempDir::new(tag);
        // A PATH with bash and gh only: the script may use nothing else. This
        // gh also records its arguments.
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        symlink(bash, bin.join("bash")).unwrap();
        let wrapper = bin.join("gh");
        std::fs::write(
            &wrapper,
            "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" >>\"$GH_ARGS\"\nexec \"$REAL_GH\" \"$@\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("real-gh"), gh.to_str().unwrap()).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/graphql", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State {
            labels: vec!["bug".into(), "queue".into()],
            ..State::default()
        }));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let Some((auth, request)) = read_request(&stream) else {
                    continue;
                };
                let (status, body) = {
                    let mut s = shared.lock().unwrap();
                    s.auth.push(auth);
                    s.answer(&request)
                };
                let body = body.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Some(Fixture { dir, url, state })
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Runs the script; it must exit 0 and never show the token. Returns what
    /// it printed.
    fn run(&self, state: &str, markdown: &str, env: &[(&str, &str)]) -> String {
        let file = self.path().join("body.md");
        std::fs::write(&file, markdown).unwrap();
        let real_gh = std::fs::read_to_string(self.path().join("real-gh")).unwrap();
        let out = Command::new(self.path().join("bin/bash"))
            // As a debugging caller would: the token must stay hidden.
            .arg("-x")
            .arg(test_support::manifest_dir().join("../../action/queue/comment.sh"))
            .current_dir(self.path())
            .env_clear()
            .env("PATH", self.path().join("bin"))
            .env("HOME", self.path())
            .env("REAL_GH", real_gh)
            .env("GH_ARGS", self.path().join("args"))
            .env("GITHUB_REPOSITORY", "o/r")
            .env("GITHUB_GRAPHQL_URL", &self.url)
            .env("GH_TOKEN", TOKEN)
            .env("GH_DEBUG", "api")
            .env("PR", "7")
            .env("STATE", state)
            .env("BODY_FILE", &file)
            .envs(env.iter().copied())
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert!(!log.contains(TOKEN), "the token was printed:\n{log}");
        log
    }

    fn fail(&self, on: &'static str, status: u16, body: Value) {
        self.state.lock().unwrap().failure = Some(Failure { on, status, body });
    }

    fn add(&self, body: &str, ours: bool) {
        let mut s = self.state.lock().unwrap();
        let id = format!("IC_{}", s.comments.len());
        s.comments.push(Comment {
            id,
            body: body.into(),
            ours,
        });
    }

    fn bodies(&self) -> Vec<String> {
        let s = self.state.lock().unwrap();
        s.comments.iter().map(|c| c.body.clone()).collect()
    }

    fn labels(&self) -> Vec<String> {
        self.state.lock().unwrap().labels.clone()
    }

    /// The calls since the last time.
    fn calls(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.state.lock().unwrap().calls)
    }
}

fn warned(log: &str) -> bool {
    log.contains("::warning title=yonk queue comment::")
}

#[test]
fn posts_once_then_updates_in_place() {
    let Some(f) = Fixture::new("queue-comment-post") else {
        return;
    };
    // Neither is ours to edit: another author's copy of the marker, and our
    // own comment about something else.
    let theirs = format!("{MARKER}\nmine now");
    let other = format!("quoting {MARKER}");
    f.add(&theirs, false);
    f.add(&other, true);

    let log = f.run("queued", "Queued.\n", &[]);
    assert!(!warned(&log), "{log}");
    assert_eq!(f.calls(), ["read", "add"]);
    let queued = comment("Queued.");
    assert_eq!(f.bodies(), [theirs.clone(), other.clone(), queued.clone()]);

    f.run("queued", "Queued.\n", &[]);
    assert_eq!(f.calls(), ["read"], "the same content does nothing");

    f.run("landed", "Landed.\n", &[]);
    assert_eq!(f.calls(), ["read", "update"]);
    assert_eq!(f.bodies(), [theirs, other, comment("Landed.")]);
    assert_eq!(f.labels(), ["bug", "queue"], "only `sent back` unlabels");
    let auth = &f.state.lock().unwrap().auth;
    assert!(auth.iter().all(|a| a == &format!("token {TOKEN}")));
}

/// GitHub may hand back other line ends than it was sent, and gh rewrites
/// control characters: a test log's colors must not make every call an update.
#[test]
fn line_ends_and_colors_are_not_a_change() {
    let Some(f) = Fixture::new("queue-comment-crlf") else {
        return;
    };
    f.add(&format!("{MARKER}\r\n{LOGO}\r\n\r\na\r\n\r\nb\r\n"), true);
    f.run("queued", "a\n\nb\n\n", &[]);
    assert_eq!(f.calls(), ["read"]);

    let colors = "\u{1b}[31mred\u{1b}[0m\u{1}\u{7f}\u{85} \u{a0}à\tend";
    f.run("queued", colors, &[]);
    assert_eq!(f.calls(), ["read", "update"]);
    assert_eq!(f.bodies(), [comment("[31mred[0m \u{a0}à\tend")]);
    f.run("queued", colors, &[]);
    assert_eq!(f.calls(), ["read"]);
}

#[test]
fn sent_back_removes_the_label() {
    let Some(f) = Fixture::new("queue-comment-label") else {
        return;
    };
    f.run("sent back", "Tests failed.", &[]);
    assert_eq!(f.calls(), ["read", "add", "unlabel"]);
    assert_eq!(f.labels(), ["bug"]);

    // Already gone: nothing to do, nothing to warn about.
    let log = f.run("sent back", "Tests failed.", &[]);
    assert!(!warned(&log), "{log}");
    assert_eq!(f.calls(), ["read"]);

    // The name is an input, and GitHub's label names ignore case.
    f.run("sent back", "Tests failed.", &[("LABEL", "BUG")]);
    assert_eq!(f.calls(), ["read", "unlabel"]);
    assert!(f.labels().is_empty());
}

#[test]
fn finds_its_comment_among_hundreds() {
    let Some(f) = Fixture::new("queue-comment-pages") else {
        return;
    };
    for i in 0..230 {
        f.add(&format!("comment {i}"), i % 2 == 0);
    }
    f.run("queued", "Queued.", &[]);
    assert_eq!(f.calls(), ["read", "read", "read", "add"]);
    f.run("landed", "Landed.", &[]);
    assert_eq!(f.calls(), ["read", "read", "read", "update"]);
    assert_eq!(f.bodies().len(), 231);
    assert_eq!(f.bodies()[230], comment("Landed."));
}

#[test]
fn github_errors_warn_and_exit_0() {
    let message = |m: &str| json!({ "message": m });
    // GraphQL reports most errors with status 200.
    let errors = |kind: &str, m: &str| {
        json!({"data": {"repository": {"pullRequest": null}},
               "errors": [{"type": kind, "message": m}]})
    };
    let cases = [
        (403, message("Resource not accessible by integration")),
        (404, message("Not Found")),
        (403, message("API rate limit exceeded for installation")),
        (429, message("You have exceeded a secondary rate limit")),
        (502, message("Server Error")),
        (200, errors("FORBIDDEN", "Resource not accessible")),
        (200, errors("NOT_FOUND", "Could not resolve")),
        (200, errors("RATE_LIMITED", "API rate limit exceeded")),
        (200, json!({"data": {"repository": {"pullRequest": null}}})),
    ];
    let Some(f) = Fixture::new("queue-comment-errors") else {
        return;
    };
    for (status, body) in cases {
        // Unread comments: posting could double ours, so it doesn't.
        f.fail("pullRequest(", status, body.clone());
        let log = f.run("sent back", "Tests failed.", &[]);
        assert!(warned(&log), "{status} {body}: {log}");
        if let Some(m) = body["message"].as_str() {
            assert!(log.contains(m), "{status} {body}: {log}");
        }
        assert_eq!(f.calls(), ["read"], "{status} {body}");

        // A failed comment doesn't keep the label on.
        f.fail("addComment", status, body.clone());
        f.state.lock().unwrap().labels = vec!["queue".into()];
        let log = f.run("sent back", "Tests failed.", &[]);
        assert_eq!(f.calls(), ["read", "add", "unlabel"], "{status} {body}");
        assert!(f.labels().is_empty() && f.bodies().is_empty());
        if body["data"].is_null() || !body["errors"].is_null() {
            assert!(warned(&log), "{status} {body}: {log}");
        }
    }
    // Text from GitHub can't start a workflow command or show the token.
    f.fail(
        "pullRequest(",
        403,
        message(&format!("no\n::add-mask::x\r\n{TOKEN}")),
    );
    let log = f.run("queued", "Queued.", &[]);
    assert!(warned(&log), "{log}");
    assert!(!log.lines().any(|l| l.starts_with("::add-mask")), "{log}");
}

/// A page that fails after the first: no second comment, but the label goes.
#[test]
fn a_failed_later_page_posts_nothing() {
    let Some(f) = Fixture::new("queue-comment-page-error") else {
        return;
    };
    for i in 0..150 {
        f.add(&format!("comment {i}"), false);
    }
    f.add(&format!("{MARKER}\nQueued."), true);
    f.fail(
        r#""cursor":"100""#,
        502,
        json!({"message": "Server Error"}),
    );
    f.run("sent back", "Tests failed.", &[]);
    assert_eq!(f.calls(), ["read", "read", "unlabel"]);
    assert_eq!(f.bodies().len(), 151);
}

#[test]
fn hostile_text_runs_nothing_and_arrives_as_written() {
    let Some(f) = Fixture::new("queue-comment-hostile") else {
        return;
    };
    // With `:>` a file appears without any program on PATH.
    let branch = "x$(:>pwned)`:>pwned`\";:>pwned;'${IFS}&&:>pwned|";
    let markdown = format!(
        "Branch `{branch}`\n\n$(:>pwned) \"}}, \"id\": \"PR_1\" \\\" \\n \\u0041 %0A & \\1\n\
         ::error::boo\n@file\ttab é 🦀 <!-- x -->\n```sh\n:>pwned\n```"
    );
    f.state.lock().unwrap().labels = vec![branch.into(), "queue".into()];
    let log = f.run("sent back", &markdown, &[("LABEL", branch)]);
    assert!(!warned(&log), "{log}");
    assert_eq!(f.bodies(), [comment(&markdown)]);
    assert_eq!(f.labels(), ["queue"]);
    f.calls();
    f.run("sent back", &markdown, &[]);
    assert_eq!(f.calls(), ["read", "unlabel"], "still the same content");

    // No value is on a command line.
    let args = std::fs::read_to_string(f.path().join("args")).unwrap();
    for value in ["pwned", "Branch", "PR_7", TOKEN] {
        assert!(!args.contains(value), "{value} in gh's arguments:\n{args}");
    }

    // Bad inputs warn before any request.
    f.calls();
    for (name, value) in [
        ("PR", "7; :>pwned"),
        ("PR", "a[$(:>pwned)]"),
        ("PR", ""),
        ("STATE", "$(:>pwned)"),
        ("GITHUB_REPOSITORY", "o/r\"$(:>pwned)"),
        ("GH_TOKEN", ""),
    ] {
        let log = f.run("queued", "Queued.", &[(name, value)]);
        assert!(warned(&log), "{name}={value}: {log}");
        assert!(f.calls().is_empty(), "{name}={value}");
    }
    assert!(!f.path().join("pwned").exists(), "hostile text was run");
}

/// No text means no comment, but a PR sent back can still be queued again.
#[test]
fn a_missing_or_empty_file_still_unlabels() {
    let Some(f) = Fixture::new("queue-comment-nofile") else {
        return;
    };
    for env in [&[("BODY_FILE", "/nonexistent")][..], &[]] {
        f.state.lock().unwrap().labels = vec!["queue".into()];
        let log = f.run("sent back", " \n", env);
        assert!(warned(&log), "{log}");
        assert_eq!(f.calls(), ["read", "unlabel"]);
        assert!(f.bodies().is_empty());
    }
}

/// The longest comment GitHub takes.
#[test]
fn a_long_text_arrives_whole() {
    let Some(f) = Fixture::new("queue-comment-long") else {
        return;
    };
    let markdown = "é\"\\\n".repeat(16_000) + "end";
    f.run("queued", &markdown, &[]);
    assert_eq!(f.bodies(), [comment(&markdown)]);
    f.calls();
    f.run("queued", &markdown, &[]);
    assert_eq!(f.calls(), ["read"]);
}
