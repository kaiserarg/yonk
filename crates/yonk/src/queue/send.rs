//! `yonk queue run --report-url`: after each batch, post what became of it to
//! a server the team chooses, with a GitHub Actions OIDC token.
//!
//! Only commit ids, pull request numbers, times and fixed words are sent. A
//! report is a note: whatever goes wrong with it is a warning, never an error,
//! and it is sent after the queue has acted, so it decides nothing.

use std::cell::RefCell;
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use yonk_core::failure::Report;
use yonk_core::queue::engine::{Backend, Build, Entry, Step, Ticket, Verdict};
use yonk_core::queue::Result;

/// The longest one report may take, the token included.
const LIMIT: Duration = Duration::from_secs(10);
/// What GitHub Actions gives a job with `id-token: write`.
const REQUEST_URL: &str = "ACTIONS_ID_TOKEN_REQUEST_URL";
const REQUEST_TOKEN: &str = "ACTIONS_ID_TOKEN_REQUEST_TOKEN";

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

/// Where reports go and how to sign them.
pub struct Sender {
    url: String,
    /// The request URL and token for an OIDC token.
    oidc: (String, String),
    built: Rc<RefCell<Built>>,
    /// Set by [`Sender::start`]; without it a report starts when its batch
    /// was built.
    started_at: Option<u64>,
}

impl Sender {
    /// A sender for `url`, or none, with a warning, if nothing can be sent
    /// there. Removes the variables that make OIDC tokens from the
    /// environment, so the test commands don't get them.
    pub fn new(url: &str) -> Option<Sender> {
        let oidc = (std::env::var(REQUEST_URL), std::env::var(REQUEST_TOKEN));
        std::env::remove_var(REQUEST_URL);
        std::env::remove_var(REQUEST_TOKEN);
        if !is_safe_url(url) {
            warn("`--report-url` must be an https:// address: nothing is sent");
            return None;
        }
        match oidc {
            (Ok(from), Ok(token)) if is_safe_url(&from) && is_token(&token) => Some(Sender {
                url: url.to_string(),
                oidc: (from, token),
                built: Rc::default(),
                started_at: None,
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

    /// Report a step that the queue has acted on.
    pub fn step(&self, step: &Step) {
        let built = self.built.borrow();
        match step {
            Step::Idle => {}
            Step::Landed { prs, commit, base } => {
                let batch = built.find(|b| b.candidate.as_deref() == Some(commit));
                self.send("landed", base, Some(commit), prs, batch);
            }
            Step::Ejected { pr, head, .. } => self.one("ejected", built.holding(*pr), *pr, head),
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
            self.one("held", Some(batch), pr, head);
        }
    }

    /// Report a step that failed, if it got as far as a batch.
    pub fn error(&self) {
        let built = self.built.borrow();
        self.batch("error", built.of(&built.head));
    }

    /// A report about one PR of `batch`; its candidate only if that held this
    /// PR alone.
    fn one(&self, result: &str, batch: Option<&Batch>, pr: u64, head: &str) {
        let alone = |b: &&Batch| matches!(&b.batch[..], [(p, _)] if *p == pr);
        let candidate = batch.filter(alone).and_then(|b| b.candidate.as_deref());
        let base = batch.map_or("", |b| b.base.as_str());
        self.send(result, base, candidate, &[(pr, head.to_string())], batch);
    }

    fn batch(&self, result: &str, batch: Option<&Batch>) {
        if let Some(b) = batch.filter(|b| !b.batch.is_empty()) {
            let candidate = b.candidate.as_deref();
            self.send(result, &b.base, candidate, &b.batch, batch);
        }
    }

    fn send(
        &self,
        result: &str,
        base: &str,
        candidate: Option<&str>,
        prs: &[(u64, String)],
        batch: Option<&Batch>,
    ) {
        let built_at = batch.map(|b| b.built_at);
        let started_at = self.started_at.or(built_at).unwrap_or_else(now);
        let body = body(
            result,
            base,
            candidate,
            prs,
            started_at,
            now().max(started_at),
        );
        if let Err(why) = self.post(&body.to_string()) {
            warn(&format!("the report of a batch was not delivered: {why}"));
        }
    }

    /// Get a token for the address and post `body` with it, within [`LIMIT`].
    /// The error names no address and no token.
    fn post(&self, body: &str) -> std::result::Result<(), String> {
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
        match curl(deadline, &self.url, &token, Some(body))? {
            (200..=299, _) => Ok(()),
            (status, _) => Err(format!("the server answered HTTP {status}")),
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

    fn next_result(&mut self) -> Result<(Ticket, Verdict, Option<Report>)> {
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
}
