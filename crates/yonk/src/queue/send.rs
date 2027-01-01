//! `yonk queue run --report-url`: after each batch, post what became of it to
//! a server the team chooses, with a GitHub Actions OIDC token.
//!
//! Only commit ids, pull request numbers, times and fixed words are sent. A
//! report is a note: whatever goes wrong with it is a warning, never an error,
//! and it is sent after the queue has acted, so it decides nothing.
//!
//! A trial (`--watch-only`) reports what would have become of each batch,
//! marked as such, and why a PR would be sent back: a word of three, and the
//! numbers of the PRs it clashes with. Never the reason's text: it can quote
//! code.
//!
//! A program that embeds the queue is told of the same steps, and of each test
//! run ([`Told`]), with or without `--report-url`; see
//! [`tell_with`](crate::tell_with).

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use yonk_core::failure::{ReasonKind, Report, Stage};
use yonk_core::queue::engine::{
    Backend, Blamed, Build, Ended, Entry, Step, Ticket, Verdict, Waiting,
};
use yonk_core::queue::runs::{Observer, TestRun};
use yonk_core::queue::Result;

/// The longest one report may take, the token included.
const LIMIT: Duration = Duration::from_secs(10);
/// What GitHub Actions gives a job with `id-token: write`.
const REQUEST_URL: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";
const REQUEST_TOKEN: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";

/// What a program that gave a function to [`tell_with`](crate::tell_with) is
/// told.
#[derive(Debug, Clone, Copy)]
pub enum Told<'a> {
    /// A full test run is over.
    TestRun(&'a TestRun<'a>),
    /// A step of the queue, as a batch report of `--report-url` says it.
    Step {
        /// The word of the report, such as `landed` or `ejected`.
        result: &'a str,
        /// Empty if no batch was built.
        base: &'a str,
        candidate: Option<&'a str>,
        prs: &'a [u64],
    },
}

/// A note to post next to the `--report-url` address.
#[derive(Debug, Clone)]
pub struct Note {
    /// Takes the place of the address's last path segment: letters, digits,
    /// `-`, `_`, `.` and `~`.
    pub segment: String,
    /// The JSON to post.
    pub body: String,
}

/// The function of a program that embeds the queue.
pub type Tell = fn(&Told<'_>) -> anyhow::Result<Option<Note>>;

/// A batch, as its build showed it.
#[derive(Default)]
struct Batch {
    base: String,
    /// Numbers and heads.
    batch: Vec<(u64, String)>,
    candidate: Option<String>,
    built_at: u64,
}

/// The batches built since the last [`Sender::start`], oldest first. A serial
/// run starts each step, so the last one is the step's. A train never starts:
/// a report finds its batch by the pull requests it is about.
#[derive(Default)]
pub struct Built {
    batches: Vec<Batch>,
    /// The batch that was next to land when the train was last advanced.
    head: Vec<u64>,
}

impl Built {
    /// The newest batch that `wanted` accepts, else the newest one.
    fn find(&self, wanted: impl Fn(&Batch) -> bool) -> Option<&Batch> {
        let found = self.batches.iter().rev().find(|b| wanted(b));
        found.or(self.batches.last())
    }

    /// The batch of exactly these pull requests, if `prs` names any.
    fn of(&self, prs: &[u64]) -> Option<&Batch> {
        self.find(|b| b.batch.len() == prs.len() && b.batch.iter().all(|(pr, _)| prs.contains(pr)))
    }

    /// The batch that holds `pr`.
    fn holding(&self, pr: u64) -> Option<&Batch> {
        self.find(|b| b.batch.iter().any(|(p, _)| *p == pr))
    }
}

/// Where to post and how to sign.
struct Target {
    url: String,
    /// The request URL and token for an OIDC token.
    oidc: (String, String),
}

impl Target {
    /// A target at `url`, or none, with a warning, if nothing can be sent
    /// there. Removes the variables that make OIDC tokens from the
    /// environment, so the test commands don't get them.
    fn new(url: &str) -> Option<Target> {
        let oidc = (std::env::var(REQUEST_URL), std::env::var(REQUEST_TOKEN));
        std::env::remove_var(REQUEST_URL);
        std::env::remove_var(REQUEST_TOKEN);
        if !is_safe_url(url) {
            warn("`--report-url` must be an https:// address: nothing is sent");
            return None;
        }
        match oidc {
            (Ok(from), Ok(token)) if is_safe_url(&from) && is_token(&token) => Some(Target {
                url: url.to_string(),
                oidc: (from, token),
            }),
            _ => {
                warn(
                    "no OIDC token to sign a report with (the job needs the permission \
                     `id-token: write`): nothing is sent",
                );
                None
            }
        }
    }

    /// Get a token for the report address and post `body` to `to` with it,
    /// within [`LIMIT`]; the status of the answer. The error names no address
    /// and no token.
    fn post(&self, to: &str, body: &str) -> std::result::Result<u16, String> {
        let deadline = Instant::now() + LIMIT;
        let (from, request) = &self.oidc;
        let join = if from.contains('?') { '&' } else { '?' };
        let from = format!("{from}{join}audience={}", encode(&self.url));
        let (status, answer) = curl(deadline, &from, request, None)?;
        let token = serde_json::from_str::<Value>(&answer)
            .ok()
            .and_then(|v| v["value"].as_str().map(str::to_string))
            .filter(|t| status == 200 && is_token(t))
            .ok_or_else(|| format!("GitHub gave no OIDC token (HTTP {status})"))?;
        curl(deadline, to, &token, Some(body)).map(|(status, _)| status)
    }
}

/// The program that is told, and where its notes go.
#[derive(Clone)]
struct Listener {
    tell: Tell,
    /// None in a trial, which posts no note.
    target: Option<Rc<Target>>,
}

impl Listener {
    fn tell(&self, told: &Told<'_>) {
        let note = match (self.tell)(told) {
            Ok(note) => note,
            Err(e) => {
                warn(&format!(
                    "the program was told of the queue and failed: {e:#}"
                ));
                return;
            }
        };
        let (Some(note), Some(target)) = (note, &self.target) else {
            return;
        };
        let sent = match beside(&target.url, &note.segment) {
            Some(url) => target.post(&url, &note.body),
            None => Err("its path segment is not one".into()),
        };
        let why = match sent {
            Ok(200..=299) => return,
            Ok(status) => format!("the server answered HTTP {status}"),
            Err(why) => why,
        };
        warn(&format!("a note of the queue run was not delivered: {why}"));
    }
}

/// `url` with `segment` in place of the last segment of its path; `None` if
/// `segment` is not one path segment.
fn beside(url: &str, segment: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~".contains(&b);
    if matches!(segment, "" | "." | "..") || !segment.bytes().all(plain) {
        return None;
    }
    let (path, query) = url.split_at(url.find(['?', '#']).unwrap_or(url.len()));
    let host = path.find("://")? + 3;
    let path = path.trim_end_matches('/');
    let end = match path.get(host..)?.rfind('/') {
        Some(slash) => host + slash,
        None => path.len(),
    };
    Some(format!("{}/{segment}{query}", &path[..end]))
}

/// Where reports go, and who is told of them.
pub struct Sender {
    /// None without `--report-url`: only a program is told.
    target: Option<Rc<Target>>,
    listener: Option<Listener>,
    built: Rc<RefCell<Built>>,
    /// Set by [`Sender::start`]; without it a report starts when its batch
    /// was built.
    started_at: Option<u64>,
    /// A trial: each report says so.
    watch_only: bool,
    /// The server keeps no trial of this repository: nothing more is sent.
    refused: Cell<bool>,
}

impl Sender {
    /// A sender to `url` that also tells `tell`, or none if there is neither
    /// (see [`Target::new`] for a `url` that can't be used).
    pub fn new(url: Option<&str>, watch_only: bool, tell: Option<Tell>) -> Option<Sender> {
        let target = url.and_then(Target::new).map(Rc::new);
        if target.is_none() && tell.is_none() {
            return None;
        }
        let listener = tell.map(|tell| Listener {
            tell,
            target: target.clone().filter(|_| !watch_only),
        });
        Some(Sender {
            target,
            listener,
            built: Rc::default(),
            started_at: None,
            watch_only,
            refused: Cell::new(false),
        })
    }

    /// What to give the test runner, so that the program is told of each run.
    pub fn observer(&self) -> Option<Observer> {
        let listener = self.listener.clone()?;
        Some(Box::new(move |run| listener.tell(&Told::TestRun(run))))
    }

    /// `backend`, noting each batch it builds.
    pub fn watch<'a>(&self, backend: Box<dyn Backend + 'a>) -> Box<dyn Backend + 'a> {
        Box::new(Recorder {
            inner: backend,
            built: Rc::clone(&self.built),
        })
    }

    /// Call before each step of a serial run.
    pub fn start(&mut self) {
        *self.built.borrow_mut() = Built::default();
        self.started_at = Some(now());
    }

    /// Call before each advance of a train, with its first batch's PRs.
    pub fn head(&self, prs: Vec<u64>) {
        self.built.borrow_mut().head = prs;
    }

    /// Report a step that the queue has acted on, or would have. `report` is
    /// that of an ejected PR; only a trial sends anything of it.
    pub fn step(&self, step: &Step, report: Option<&Report>) {
        let built = self.built.borrow();
        match step {
            Step::Idle => {}
            Step::Landed { prs, commit, base } => {
                let batch = built.find(|b| b.candidate.as_deref() == Some(commit));
                self.send("landed", base, Some(commit), prs, batch, None);
            }
            Step::Ejected { pr, head, .. } => {
                self.one("ejected", built.holding(*pr), *pr, head, report);
            }
            Step::Split { left, right, .. } => {
                let prs: Vec<u64> = left.iter().chain(right).copied().collect();
                self.batch("split", built.of(&prs));
            }
            Step::MainMoved => self.batch("moved", built.of(&built.head)),
        }
    }

    /// Report a PR that keeps its place because main is broken.
    pub fn held(&self, pr: u64) {
        let built = self.built.borrow();
        let Some(batch) = built.holding(pr) else {
            return;
        };
        if let Some((_, head)) = batch.batch.iter().find(|(p, _)| *p == pr) {
            self.one("held", Some(batch), pr, head, None);
        }
    }

    /// Report a step that failed, if it got as far as a batch.
    pub fn error(&self) {
        let built = self.built.borrow();
        self.batch("error", built.of(&built.head));
    }

    /// A report about one PR of `batch`; its candidate only if that held this
    /// PR alone.
    fn one(
        &self,
        result: &str,
        batch: Option<&Batch>,
        pr: u64,
        head: &str,
        report: Option<&Report>,
    ) {
        let alone = |b: &&Batch| matches!(&b.batch[..], [(p, _)] if *p == pr);
        let candidate = batch.filter(alone).and_then(|b| b.candidate.as_deref());
        let base = batch.map_or("", |b| b.base.as_str());
        let prs = [(pr, head.to_string())];
        self.send(result, base, candidate, &prs, batch, report);
    }

    fn batch(&self, result: &str, batch: Option<&Batch>) {
        if let Some(b) = batch.filter(|b| !b.batch.is_empty()) {
            let candidate = b.candidate.as_deref();
            self.send(result, &b.base, candidate, &b.batch, batch, None);
        }
    }

    fn send(
        &self,
        result: &str,
        base: &str,
        candidate: Option<&str>,
        prs: &[(u64, String)],
        batch: Option<&Batch>,
        report: Option<&Report>,
    ) {
        self.post_report(result, base, candidate, prs, batch, report);
        if let Some(listener) = &self.listener {
            let prs: Vec<u64> = prs.iter().map(|(pr, _)| *pr).collect();
            listener.tell(&Told::Step {
                result,
                base,
                candidate,
                prs: &prs,
            });
        }
    }

    fn post_report(
        &self,
        result: &str,
        base: &str,
        candidate: Option<&str>,
        prs: &[(u64, String)],
        batch: Option<&Batch>,
        report: Option<&Report>,
    ) {
        let Some(target) = self.target.as_ref().filter(|_| !self.refused.get()) else {
            return;
        };
        let built_at = batch.map(|b| b.built_at);
        let started_at = self.started_at.or(built_at).unwrap_or_else(now);
        let mut body = body(
            result,
            base,
            candidate,
            prs,
            started_at,
            now().max(started_at),
        );
        if self.watch_only {
            mark_trial(&mut body, prs, report);
        }
        match target.post(&target.url, &body.to_string()) {
            Ok(200..=299) => {}
            // No failure: a trial there ends, or was never started.
            Ok(409) if self.watch_only => {
                self.refused.set(true);
                super::watch::say(
                    true,
                    "the server of `--report-url` has no running trial of this repository: \
                     it kept no result, and gets no more from this run",
                );
            }
            Ok(status) => undelivered(&format!("the server answered HTTP {status}")),
            Err(why) => undelivered(&why),
        }
    }
}

/// The JSON of one report.
fn body(
    result: &str,
    base: &str,
    candidate: Option<&str>,
    prs: &[(u64, String)],
    started_at: u64,
    finished_at: u64,
) -> Value {
    let prs: Vec<Value> = prs
        .iter()
        .map(|(number, head)| json!({"number": number, "head": head}))
        .collect();
    json!({
        "version": 1,
        "base": base,
        "candidate": candidate,
        "result": result,
        "pull_requests": prs,
        "started_at": started_at,
        "finished_at": finished_at,
    })
}

/// Say in `body`, the report on `prs`, that it is of a trial, and why the PR
/// would be sent back if `report` tells.
fn mark_trial(body: &mut Value, prs: &[(u64, String)], report: Option<&Report>) {
    body["watch_only"] = json!(true);
    // The policy is none of the three reasons.
    let Some(report) = report.filter(|r| r.kind() != Some(ReasonKind::Policy)) else {
        return;
    };
    body["reason"] = json!(match report.stage() {
        Stage::Conflict => "conflict",
        Stage::SemanticCheck => "check",
        Stage::Quick | Stage::Tests | Stage::Timeout => "tests",
    });
    // The number is read from a commit message, so it can be anything.
    let clash = report.clash().and_then(|c| c.pr()).filter(|pr| {
        (1..=u64::from(u32::MAX)).contains(pr) && prs.iter().all(|(own, _)| own != pr)
    });
    if let Some(pr) = clash {
        body["clashes_with"] = json!([pr]);
    }
}

/// GET `url`, or POST `body` to it, with `token`; the status and the answer.
/// Redirects are not followed.
fn curl(
    deadline: Instant,
    url: &str,
    token: &str,
    body: Option<&str>,
) -> std::result::Result<(u16, String), String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err("it took more than 10 seconds".into());
    }
    let mut cmd = Command::new("curl");
    // `-q` first: a `.curlrc` must not add to the request.
    cmd.args(["-q", "--silent", "--globoff", "--max-filesize", "65536"])
        .args(["--max-time", &format!("{:.3}", left.as_secs_f64())])
        .args(["--write-out", "\n%{http_code}", "--config", "-"]);
    // Plain HTTP is only for this machine, so never through a proxy.
    if url.starts_with("http://") {
        cmd.args(["--noproxy", "*"]);
    }
    if let Some(body) = body {
        cmd.args(["--header", "Content-Type: application/json"])
            .args(["--data-raw", body]);
    }
    let mut child = cmd
        .arg("--url")
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl can't be run: {e}"))?;
    // The token goes over stdin: other processes can read the arguments.
    if let Some(mut stdin) = child.stdin.take() {
        // If curl is gone already, its exit status says so.
        let _ = writeln!(stdin, "header = \"Authorization: Bearer {token}\"");
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("curl failed: {e}"))?;
    if !out.status.success() {
        return Err(match out.status.code() {
            Some(28) => "it took more than 10 seconds".into(),
            Some(code) => format!("curl failed with exit code {code}"),
            None => "curl was stopped".into(),
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (answer, status) = text.rsplit_once('\n').ok_or("curl gave no status")?;
    let status = status.parse().map_err(|_| "curl gave no status")?;
    Ok((status, answer.to_string()))
}

/// Whether a token may be sent to `url`: HTTPS, or HTTP to this machine.
fn is_safe_url(url: &str) -> bool {
    if !url.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', '\\']) {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    };
    match scheme {
        "https" => true,
        "http" => matches!(host, "127.0.0.1" | "localhost" | "[::1]"),
        _ => false,
    }
}

/// Whether `token` can stand in a header line of a curl config file.
fn is_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

/// `text` as a value in a URL's query.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

fn undelivered(why: &str) {
    warn(&format!("the report of a batch was not delivered: {why}"));
}

fn warn(why: &str) {
    eprintln!("yonk: warning: {why}");
}

/// A backend that notes the batch of each build. It passes on every method:
/// one left out would silently get its default, so the lint below refuses it.
struct Recorder<'a> {
    inner: Box<dyn Backend + 'a>,
    built: Rc<RefCell<Built>>,
}

impl Recorder<'_> {
    fn note(&self, tip: &str, batch: &[&Entry]) {
        self.built.borrow_mut().batches.push(Batch {
            base: tip.to_string(),
            batch: batch.iter().map(|e| (e.pr, e.head.clone())).collect(),
            candidate: None,
            built_at: now(),
        });
    }

    /// Note that `build` holds the first `built` PRs.
    fn built(&self, build: &Build, built: usize) {
        if let Build::Merged(candidate) = build {
            if let Some(last) = self.built.borrow_mut().batches.last_mut() {
                last.batch.truncate(built);
                last.candidate = Some(candidate.clone());
            }
        }
    }
}

#[deny(clippy::missing_trait_methods)]
impl Backend for Recorder<'_> {
    fn tip(&mut self) -> Result<String> {
        self.inner.tip()
    }

    fn build(&mut self, tip: &str, batch: &[&Entry]) -> Result<Build> {
        self.note(tip, batch);
        let build = self.inner.build(tip, batch)?;
        self.built(&build, batch.len());
        Ok(build)
    }

    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> Result<(Build, usize)> {
        self.note(tip, batch);
        let (build, built) = self.inner.build_prefix(tip, batch)?;
        self.built(&build, built);
        Ok((build, built))
    }

    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> Result<Verdict> {
        self.inner.test(tip, candidate, batch)
    }

    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Verdict> {
        self.inner.test_within(tip, candidate, batch, timeout)
    }

    fn test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }

    fn test_report(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.test_report(tip, candidate, batch, timeout)
    }

    fn quick_enabled(&self) -> bool {
        self.inner.quick_enabled()
    }

    fn quick_test(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<(Verdict, Option<Report>)> {
        self.inner.quick_test(tip, candidate, batch, timeout)
    }

    fn quick_test_main(&mut self, tip: &str, timeout: Option<Duration>) -> Result<Option<Verdict>> {
        self.inner.quick_test_main(tip, timeout)
    }

    fn explain_build(&mut self, tip: &str, entry: &Entry, build: &Build) -> Option<Report> {
        self.inner.explain_build(tip, entry, build)
    }

    fn blame(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Vec<Blamed>> {
        self.inner.blame(tip, candidate, batch, timeout)
    }

    fn waiting(&self) -> Vec<Waiting> {
        self.inner.waiting()
    }

    fn parallel_limit(&self) -> usize {
        self.inner.parallel_limit()
    }

    fn start_test(
        &mut self,
        base: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> Result<Ticket> {
        self.inner.start_test(base, candidate, batch, timeout)
    }

    fn next_result(&mut self) -> Result<Ended> {
        self.inner.next_result()
    }

    fn cancel(&mut self, ticket: Ticket) -> Result<()> {
        self.inner.cancel(ticket)
    }

    fn land(&mut self, tip: &str, candidate: &str) -> Result<bool> {
        self.inner.land(tip, candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_goes_only_over_https_or_to_this_machine() {
        for url in [
            "https://example.com/api/v1/batches",
            "https://example.com:8443/x?y=1",
            "http://127.0.0.1:9/x",
            "http://localhost/x",
            "http://[::1]:80/x",
        ] {
            assert!(is_safe_url(url), "{url}");
        }
        for url in [
            "",
            "example.com",
            "https://",
            "-K/etc/passwd",
            "file:///etc/passwd",
            "http://example.com/",
            "http://localhost.example.com/",
            "http://localhost@example.com/",
            "http://127.0.0.1:80@example.com/",
            "https://exa mple.com/",
            "https://example.com/\nurl = x",
        ] {
            assert!(!is_safe_url(url), "{url}");
        }
    }

    #[test]
    fn a_note_goes_beside_the_report_address() {
        for (url, want) in [
            ("https://a.b/api/v1/batches", "https://a.b/api/v1/runs"),
            ("https://a.b/api/batches/", "https://a.b/api/runs"),
            ("https://a.b/batches?k=/x", "https://a.b/runs?k=/x"),
            ("http://127.0.0.1:9/x#y/z", "http://127.0.0.1:9/runs#y/z"),
            ("https://a.b", "https://a.b/runs"),
            ("https://a.b/", "https://a.b/runs"),
        ] {
            assert_eq!(beside(url, "runs").as_deref(), Some(want), "{url}");
        }
        for segment in ["", ".", "..", "a/b", "a?b", "a#b", "%2e%2e", "a b", "é"] {
            assert_eq!(beside("https://a.b/c", segment), None, "{segment}");
        }
    }

    #[test]
    fn the_audience_is_encoded() {
        assert_eq!(
            encode("https://a.b/c?d=1&e"),
            "https%3A%2F%2Fa.b%2Fc%3Fd%3D1%26e"
        );
    }

    #[test]
    fn the_exact_json() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let prs = [(7, b.clone())];
        assert_eq!(
            body("landed", &a, Some(&c), &prs, 100, 160),
            json!({
                "version": 1,
                "base": a,
                "candidate": c,
                "result": "landed",
                "pull_requests": [{"number": 7, "head": b}],
                "started_at": 100,
                "finished_at": 160,
            })
        );
        assert_eq!(
            body("error", &a, None, &prs, 1, 2)["candidate"],
            Value::Null
        );
    }

    #[test]
    fn a_trial_says_why_in_one_word_and_names_only_other_pull_requests() {
        let head = "b".repeat(40);
        let prs = [(7, head.clone())];
        let marked = |report: Option<&Report>| {
            let mut value = body("ejected", &head, None, &prs, 1, 2);
            mark_trial(&mut value, &prs, report);
            assert_eq!(value["watch_only"], json!(true));
            (value["reason"].clone(), value["clashes_with"].clone())
        };
        for (stage, word) in [
            (Stage::Conflict, "conflict"),
            (Stage::SemanticCheck, "check"),
            (Stage::Quick, "tests"),
            (Stage::Tests, "tests"),
            (Stage::Timeout, "tests"),
        ] {
            assert_eq!(
                marked(Some(&Report::new(stage))),
                (json!(word), Value::Null)
            );
        }
        let max = u64::from(u32::MAX);
        for (pr, named) in [
            (3, json!([3])),
            (max, json!([max])),
            (7, Value::Null),
            (0, Value::Null),
            (max + 1, Value::Null),
        ] {
            let mut report = Report::new(Stage::Conflict);
            report.set_clash(Some(pr), Some("secret.py::name"));
            report.set_log("secret.py");
            assert_eq!(marked(Some(&report)), (json!("conflict"), named));
        }
        // Refused by the policy, or nothing is known.
        assert_eq!(marked(Some(&Report::policy())), (Value::Null, Value::Null));
        assert_eq!(marked(None), (Value::Null, Value::Null));
    }
}
