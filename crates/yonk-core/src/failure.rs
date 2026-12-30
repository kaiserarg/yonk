//! Failure report: why the merge queue sent a pull request back.
//!
//! A [`Report`] says what broke, where, and how the log ended, as short
//! Markdown (for a PR comment or an agent) or JSON. It is plain data: no Git,
//! no queue types, no I/O.
//!
//! Logs and test names are untrusted. The setters remove ANSI codes, control
//! characters and anything that looks like a secret from the *whole* input
//! before they cut it, because a cut could drop the prefix that gives a secret
//! away. A private key is recognized by its BEGIN line, or by three whole lines
//! from its middle. [`Report::from_json`] keeps what it reads verbatim, so
//! [`Report::to_markdown`] cleans every string again.

use serde::{Deserialize, Serialize};

/// Longest log tail a report keeps, and longest Markdown it prints, in bytes.
pub const MAX_BYTES: usize = 4096;
/// Most lines of Markdown a report prints.
pub const MAX_LINES: usize = 40;

/// Longest name, error line, commit or function, in bytes, before the `…`.
const MAX_FIELD: usize = 160;
/// Failing tests a report stores; it counts the rest.
const MAX_TESTS: usize = 10;
/// Error lines kept per failing test.
const MAX_ERRORS: usize = 3;
/// Failing tests the Markdown names, and the bytes they may take.
const SHOWN_TESTS: usize = 5;
const SHOWN_TEST_BYTES: usize = 2000;

const REDACTED: &str = "[redacted]";
/// First line of the log in the Markdown when earlier lines are missing.
const CUT: &str = "…";

/// The queue step that failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Conflict,
    SemanticCheck,
    Quick,
    Tests,
    Timeout,
}

impl Stage {
    fn headline(self) -> &'static str {
        match self {
            Stage::Conflict => "Merge conflict with main",
            Stage::SemanticCheck => "Semantic check failed after merging main",
            Stage::Quick => "Quick checks failed after merging main",
            Stage::Tests => "Tests failed after merging main",
            Stage::Timeout => "Checks timed out after merging main",
        }
    }
}

/// What sent a pull request back, where the [`Stage`] alone doesn't say. A
/// field of its own, so that an older yonk still reads the stored failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasonKind {
    /// Refused by the repository's policy, at the semantic check's stage.
    Policy,
}

/// A failing test and its first error lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailingTest {
    name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    errors: Vec<String>,
}

impl FailingTest {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }
}

/// What the pull request clashes with, as far as it is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clash {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pr: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    function: Option<String>,
}

impl Clash {
    pub fn pr(&self) -> Option<u64> {
        self.pr
    }

    pub fn function(&self) -> Option<&str> {
        self.function.as_deref()
    }
}

/// Why a pull request was sent back. See the module docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    stage: Stage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<ReasonKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clash: Option<Clash>,
    #[serde(default)]
    tests: Vec<FailingTest>,
    #[serde(default)]
    tests_omitted: usize,
    #[serde(default)]
    log: String,
    #[serde(default)]
    log_cut: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    head: Option<String>,
}

impl Report {
    pub fn new(stage: Stage) -> Self {
        Report {
            stage,
            kind: None,
            clash: None,
            tests: Vec::new(),
            tests_omitted: 0,
            log: String::new(),
            log_cut: false,
            main: None,
            head: None,
        }
    }

    /// The report of a pull request that the repository's policy refused.
    pub fn policy() -> Self {
        Report {
            kind: Some(ReasonKind::Policy),
            ..Report::new(Stage::SemanticCheck)
        }
    }

    pub fn kind(&self) -> Option<ReasonKind> {
        self.kind
    }

    /// Add a failing test with its error output, of which the first lines are
    /// kept. Past the tenth test only the count grows.
    pub fn add_test(&mut self, name: &str, output: &str) {
        if self.tests.len() >= MAX_TESTS {
            self.tests_omitted = self.tests_omitted.saturating_add(1);
            return;
        }
        let output = clean(output);
        let lines = output.lines().filter(|l| !l.trim().is_empty());
        self.tests.push(FailingTest {
            name: clean_field(name),
            errors: lines.take(MAX_ERRORS).map(clip).collect(),
        });
    }

    /// Keep the end of `log`, at most [`MAX_BYTES`] of it. Pass the whole log,
    /// not a tail you cut yourself: a private key whose BEGIN line is already
    /// gone is recognized only from three whole lines of it, and a line that
    /// is cut in the middle stays.
    pub fn set_log(&mut self, log: &str) {
        let log = clean(log);
        let log = log.trim_end();
        let end = tail(log, MAX_BYTES);
        self.log_cut = end.len() < log.len();
        self.log = end.to_string();
    }

    /// Name the pull request and the function this one clashes with.
    pub fn set_clash(&mut self, pr: Option<u64>, function: Option<&str>) {
        let function = function.map(clean_field);
        self.clash = (pr.is_some() || function.is_some()).then_some(Clash { pr, function });
    }

    /// The commit of main the pull request was tested on.
    pub fn set_main(&mut self, commit: &str) {
        self.main = Some(clean_field(commit));
    }

    /// The head commit of the pull request.
    pub fn set_head(&mut self, commit: &str) {
        self.head = Some(clean_field(commit));
    }

    fn headline(&self) -> &'static str {
        match self.kind {
            Some(ReasonKind::Policy) => "Refused by the repository's policy",
            None => self.stage.headline(),
        }
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn clash(&self) -> Option<&Clash> {
        self.clash.as_ref()
    }

    pub fn tests(&self) -> &[FailingTest] {
        &self.tests
    }

    /// How many failing tests were left out of [`Report::tests`].
    pub fn tests_omitted(&self) -> usize {
        self.tests_omitted
    }

    pub fn log(&self) -> &str {
        &self.log
    }

    /// Whether [`Report::log`] is only the end of the log.
    pub fn log_cut(&self) -> bool {
        self.log_cut
    }

    pub fn main(&self) -> Option<&str> {
        self.main.as_deref()
    }

    pub fn head(&self) -> Option<&str> {
        self.head.as_deref()
    }

    /// The report as JSON. It is not Markdown: `@` and backticks stay as they
    /// are.
    pub fn to_json(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }

    /// Read a report back from [`Report::to_json`], verbatim.
    pub fn from_json(json: &str) -> Result<Report, serde_json::Error> {
        serde_json::from_str(json)
    }

    /// The report as Markdown, most useful first: at most [`MAX_LINES`] lines
    /// and [`MAX_BYTES`] bytes. The log gets the room the rest leaves.
    pub fn to_markdown(&self) -> String {
        let mut top = format!("**{}**\n", self.headline());
        if let Some(clash) = &self.clash {
            let pr = clash.pr.map(|n| format!("PR #{n}"));
            let function = clash.function.as_deref().map(code);
            let what = match (pr, function) {
                (Some(pr), Some(function)) => Some(format!("{pr} in {function}")),
                (pr, function) => pr.or(function),
            };
            if let Some(what) = what {
                top.push_str(&format!("\nClashes with {what}\n"));
            }
        }
        let tests = self.tests_markdown();
        if !tests.is_empty() {
            top.push_str(&format!("\n{tests}"));
        }

        let commits: Vec<String> = [("main", &self.main), ("PR head", &self.head)]
            .into_iter()
            .filter_map(|(label, sha)| Some(format!("{label} {}", code(sha.as_deref()?))))
            .collect();
        let bottom = match commits.is_empty() {
            true => String::new(),
            false => format!("\n{}\n", commits.join(", ")),
        };

        let lines = top.lines().count() + bottom.lines().count();
        let log = self.log_markdown(
            MAX_LINES.saturating_sub(lines),
            MAX_BYTES.saturating_sub(top.len() + bottom.len()),
        );
        top + &log + &bottom
    }

    fn tests_markdown(&self) -> String {
        let mut out = String::new();
        let mut shown = 0;
        for test in self.tests.iter().take(SHOWN_TESTS) {
            let mut item = format!("- {}\n", code(&test.name));
            for error in test.errors.iter().take(MAX_ERRORS) {
                item.push_str(&format!("  - {}\n", code(error)));
            }
            if out.len() + item.len() > SHOWN_TEST_BYTES {
                break;
            }
            out.push_str(&item);
            shown += 1;
        }
        let more = self.tests_omitted.saturating_add(self.tests.len() - shown);
        if more > 0 {
            out.push_str(&format!("- and {more} more\n"));
        }
        out
    }

    /// The end of the log in a code fence, after a blank line, within `lines`
    /// and `bytes` in total. Empty when there is no log or no room.
    fn log_markdown(&self, lines: usize, bytes: usize) -> String {
        const OPEN: &str = "\n```text\n";
        const CLOSE: &str = "```\n";
        let log = clean(&self.log);
        let log = log.trim_end();
        let end = tail(log, MAX_BYTES);
        // Defuse before counting: it adds bytes. After it, cut only the front.
        let text = defuse(end);
        // The blank line, both fences and the cut mark.
        let lines = lines.saturating_sub(4);
        let bytes = bytes.saturating_sub(OPEN.len() + CLOSE.len() + CUT.len() + 1);
        if text.is_empty() || lines == 0 || bytes < 2 {
            return String::new();
        }

        let (mut start, mut taken) = (text.len(), 0);
        for line in text.rsplit('\n').take(lines) {
            if taken + line.len() + 1 > bytes {
                break;
            }
            taken += line.len() + 1;
            start = text.len() + 1 - taken;
        }
        let kept = match taken {
            0 => tail(&text, bytes - 1), // the last line alone is too long
            _ => &text[start..],
        };
        let cut = self.log_cut || end.len() < log.len() || kept.len() < text.len();
        let mark = if cut {
            format!("{CUT}\n")
        } else {
            String::new()
        };
        format!("{OPEN}{mark}{kept}\n{CLOSE}")
    }
}

// ---- Cutting and quoting.

/// The last `max` bytes of `s` or a little less, from a character boundary.
fn tail(s: &str, max: usize) -> &str {
    let mut at = s.len().saturating_sub(max);
    while !s.is_char_boundary(at) {
        at += 1;
    }
    &s[at..]
}

/// The first [`MAX_FIELD`] bytes of trimmed `s`, with a `…` if that cut it.
fn clip(s: &str) -> String {
    let s = s.trim();
    if s.len() <= MAX_FIELD {
        return s.to_string();
    }
    let mut at = MAX_FIELD;
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    format!("{}…", &s[..at])
}

fn clean_field(s: &str) -> String {
    clip(&clean(s))
}

/// Untrusted text as inline code on one line.
fn code(s: &str) -> String {
    let s = clean(s).replace('\n', " ").replace('`', "'");
    // Clipped text ends in `…`, over the limit: don't clip it twice.
    let s = match s.trim().strip_suffix('…') {
        Some(cut) if cut.len() <= MAX_FIELD => s.trim().to_string(),
        _ => clip(&s),
    };
    match s.is_empty() {
        true => "`(unnamed)`".to_string(),
        false => format!("`{}`", defuse(&s)),
    }
}

/// Break up what Markdown would act on, with zero-width spaces: `@name`
/// mentions, and runs of three backticks, which could close a code fence.
fn defuse(s: &str) -> String {
    const ZWSP: char = '\u{200b}';
    let mut out = String::with_capacity(s.len());
    let mut ticks = 0;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        ticks = if c == '`' { ticks + 1 } else { 0 };
        let mention = c == '@' && chars.peek().is_some_and(|n| n.is_alphanumeric());
        if mention || ticks == 2 {
            out.push(ZWSP);
            ticks = 0;
        }
    }
    out
}

// ---- Cleaning. Every step is linear in the input: a failed match looks ahead
// a bounded distance or up to the next word, a successful one is consumed.

/// `text` without ANSI codes, control and invisible characters, and secrets.
/// Lines end in `\n`. Run it on whole texts, before any cut.
fn clean(text: &str) -> String {
    let text = strip_ansi(text);
    // Before redacting: an invisible character could split a token.
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => plain.push('\n'),
            '\n' | '\t' => plain.push(c),
            c if c.is_control() || is_invisible(c) => {}
            c => plain.push(c),
        }
    }
    redact(&plain)
}

fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// `text` without ANSI escape sequences, like `strip_ansi` in the CLI's
/// `agent_out.rs`, except that a malformed code never takes the first letter
/// of a secret with it: `ESC ghp_...` would lose the `g` that gives it away.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('\x1b') {
        out.push_str(before);
        let b = after.as_bytes();
        let skip = match escape_len(b) {
            0 => 0,
            _ if starts_secret(b) => 0,
            n if starts_secret(&b[n - 1..]) => n - 1,
            n => n,
        };
        rest = &after[skip..];
    }
    out.push_str(rest);
    out
}

/// How many of the bytes after an ESC belong to its code. All of them are
/// ASCII, or an OSC payload up to its ASCII terminator, so the end is always
/// a character boundary.
fn escape_len(b: &[u8]) -> usize {
    // `skip` bytes, those that `inside` accepts, then one byte in `last`.
    let run = |skip: usize, inside: fn(&u8) -> bool, last: std::ops::RangeInclusive<u8>| {
        let n = skip + b.iter().skip(skip).take_while(|c| inside(c)).count();
        n + usize::from(b.get(n).is_some_and(|c| last.contains(c)))
    };
    match b.first() {
        Some(b'[') => run(1, |c| matches!(c, 0x20..=0x3f), 0x40..=0x7e),
        Some(b']') => {
            let end = b.iter().position(|c| matches!(c, b'\n' | 0x07 | 0x1b));
            match end.map(|n| (n, b[n], b.get(n + 1))) {
                Some((n, 0x07, _)) => n + 1,
                Some((n, 0x1b, Some(b'\\'))) => n + 2,
                // Unterminated: drop the introducer, keep the payload as text.
                _ => 1,
            }
        }
        // nF escapes (`ESC ( B`): intermediates, then one final byte.
        Some(0x20..=0x2f) => run(0, |c| matches!(c, 0x20..=0x2f), 0x30..=0x7e),
        Some(0x30..=0x7e) => 1,
        _ => 0,
    }
}

const PEM_BEGIN: &str = "-----BEGIN ";
/// Token prefixes that count anywhere. Inside a word the token also needs a
/// digit: `highs_and_lows_are_reported` is a test name.
const PREFIXES: [&str; 16] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxr-",
    "xoxs-",
    "sk_live_",
    "rk_live_",
    "AIza",
    "eyJ",
];
/// Token prefixes that also end ordinary words, such as `task-`.
const WORD_PREFIXES: [&str; 5] = ["sk-", "sk_test_", "xapp-", "npm_", "hf_"];
const AWS_PREFIXES: [&str; 2] = ["AKIA", "ASIA"];
/// A name that contains one of these holds a secret.
const KEY_PARTS: [&str; 4] = ["password", "passwd", "passphrase", "secret"];
/// A name that ends in one of these holds a secret.
const KEY_ENDS: [&str; 16] = [
    "token",
    "api_key",
    "api-key",
    "apikey",
    "access_key",
    "private_key",
    "credentials",
    "access-key",
    "private-key",
    // `accessKey`, in lower case.
    "accesskey",
    "privatekey",
    "accountkey",
    // Not a bare `pass` or `pwd`: those are test counts and the directory.
    "_pass",
    "-pass",
    "_pwd",
    "bearer",
];
/// Headers whose whole value is secret, by the end of their name.
const HEADER_ENDS: [&str; 2] = ["authorization", "cookie"];
/// Words before the secret in a value such as `Bearer x`.
const SCHEMES: [&str; 3] = ["bearer", "basic", "token"];

/// Whether a secret, or the name of one, starts right here.
fn starts_secret(b: &[u8]) -> bool {
    let mut names = KEY_PARTS.iter().chain(&KEY_ENDS).chain(&HEADER_ENDS);
    let exact = PREFIXES.iter().chain(&WORD_PREFIXES).chain(&AWS_PREFIXES);
    b.starts_with(PEM_BEGIN.as_bytes())
        || exact.into_iter().any(|p| b.starts_with(p.as_bytes()))
        || names.any(|n| {
            b.get(..n.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(n.as_bytes()))
        })
}

/// Replace what looks like a secret, in one pass from left to right.
fn redact(text: &str) -> String {
    let b = text.as_bytes();
    // ASCII only: `to_lowercase` would shift the offsets.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut copied) = (0, 0);
    let (mut word_end, mut run_end) = (0, 0);
    // A secret further on, found from the name before it.
    let mut ahead: Option<(usize, usize)> = None;
    // The end of the last block that its label shows is not a private key.
    let mut public_end = 0;
    while i < b.len() {
        let mut hit = None;
        if let Some((start, end)) = ahead {
            if start <= i {
                ahead = None;
                hit = Some(end).filter(|&end| end > i);
            }
        }
        // Before the tokens: one of them could take only the first line.
        if hit.is_none() && i >= public_end {
            if let Some(end) = key_lines_end(b, i) {
                if is_public_block(b, i, end) {
                    public_end = end;
                } else {
                    hit = Some(end);
                }
            }
        }
        if hit.is_none() {
            if i >= word_end && is_word(b[i]) {
                word_end = i + count(&b[i..], is_word);
                ahead = secret_after(b, &lower, i, word_end);
            }
            if i >= run_end && is_base64(b[i]) {
                run_end = i + count(&b[i..], is_base64);
                let escaped = usize::from(run_end - i == 41 && after_escape(b, i + 1));
                if is_aws_secret(&b[i + escaped..run_end]) {
                    match escaped {
                        0 => hit = Some(run_end),
                        _ => ahead = Some((i + 1, run_end)),
                    }
                }
            }
            hit = hit
                .or_else(|| pem_end(text, i))
                .or_else(|| token_end(b, i))
                .or_else(|| userinfo_end(b, i));
        }
        let Some(mut end) = hit else {
            i += 1;
            continue;
        };
        // A key block that starts inside the match goes on after it.
        let mut block = i;
        for (at, _) in text[i..end].match_indices(PEM_BEGIN.trim_end()) {
            if i + at >= block {
                block = pem_end(text, i + at).unwrap_or(block);
            }
        }
        end = end.max(block);
        out.push_str(&text[copied..i]);
        out.push_str(REDACTED);
        i = end;
        copied = end;
    }
    out.push_str(&text[copied..]);
    out
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')
}

fn is_base64(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'/' | b'+')
}

fn is_quote(c: u8) -> bool {
    matches!(c, b'"' | b'\'' | b'`')
}

fn count(b: &[u8], accept: fn(u8) -> bool) -> usize {
    b.iter().take_while(|&&c| accept(c)).count()
}

fn skip_blanks(b: &[u8], i: usize) -> usize {
    i + count(&b[i..], |c| matches!(c, b' ' | b'\t'))
}

fn line_end(b: &[u8], i: usize) -> usize {
    i + count(&b[i..], |c| c != b'\n')
}

/// Whether `i` follows an escape written out as text, such as `\n`.
fn after_escape(b: &[u8], i: usize) -> bool {
    i >= 2 && b[i - 2] == b'\\' && matches!(b[i - 1], b'n' | b'r' | b't')
}

/// 40 characters with upper case, lower case and digits. A commit has no upper
/// case letters.
fn is_aws_secret(run: &[u8]) -> bool {
    run.len() == 40
        && run.iter().any(u8::is_ascii_uppercase)
        && run.iter().any(u8::is_ascii_lowercase)
        && run.iter().any(u8::is_ascii_digit)
}

/// The end of the private key block that starts at `i`: past its END line, or
/// the end of the text if it has none.
fn pem_end(text: &str, i: usize) -> Option<usize> {
    const NEAR: usize = 80;
    let b = text.as_bytes();
    if !b[i..].starts_with(PEM_BEGIN.as_bytes()) {
        return None;
    }
    let find = |from: usize, what: &str| {
        let line = &b[from..line_end(&b[..b.len().min(from + NEAR)], from)];
        let at = line
            .windows(what.len())
            .position(|w| w == what.as_bytes())?;
        Some(from + at + what.len())
    };
    let body = find(i + PEM_BEGIN.len(), "PRIVATE KEY")?;
    const END: &str = "-----END";
    Some(match text[body..].find(END) {
        Some(at) => {
            let end = body + at + END.len();
            find(end, "-----").unwrap_or(end)
        }
        None => b.len(),
    })
}

/// The end of the lines at `i` that look like the middle of a private key whose
/// BEGIN line is gone: only base64, all as wide as `openssl` or `ssh-keygen`
/// writes them, and then maybe a shorter last line.
fn key_lines_end(b: &[u8], i: usize) -> Option<usize> {
    // `openssl` and `ssh-keygen`. Not 76: `base64` and MIME print that.
    const WIDTHS: [usize; 2] = [64, 70];
    // A lone digest or signature in base64 is at most 88 characters (64 bytes),
    // so two lines, and a P-256 key is only three. More lines would miss that
    // key and still not tell a certificate from an RSA key, which is as long:
    // `is_public_block` does that by the label.
    const MIN_LINES: usize = 3;
    // A shorter last line is part of the key from this length on, or if it has
    // a digit or a `=`. Otherwise it is a word, such as `FAIL`.
    const NOT_A_WORD: usize = 16;

    if i > 0 && b[i - 1] != b'\n' {
        return None;
    }
    let (mut from, mut end) = (i, i);
    let (mut lines, mut width, mut digit) = (0, 0, false);
    while from < b.len() {
        let stop = line_end(b, from);
        let line = b[from..stop].trim_ascii();
        let body = count(line, is_base64);
        let padding = &line[body..];
        if body == 0 || padding.len() > 2 || padding.iter().any(|&c| c != b'=') {
            break;
        }
        if lines == 0 {
            width = line.len();
            if !WIDTHS.contains(&width) {
                return None;
            }
        }
        let has_digit = line.iter().any(u8::is_ascii_digit);
        let full = line.len() == width;
        let fits = if full {
            // Hex digests and plain words have letters of one case only.
            line.iter().any(u8::is_ascii_uppercase) && line.iter().any(u8::is_ascii_lowercase)
        } else {
            let not_a_word = has_digit || !padding.is_empty() || line.len() >= NOT_A_WORD;
            line.len() < width && not_a_word
        };
        if !fits {
            break;
        }
        lines += 1;
        digit |= has_digit;
        end = stop;
        // No digit in three lines: names in CamelCase. Stop here, so that a
        // failed match reads only a few lines and the scan stays linear.
        if lines == MIN_LINES && !digit {
            return None;
        }
        if !full || !padding.is_empty() {
            break;
        }
        from = stop + 1;
    }
    (lines >= MIN_LINES).then_some(end)
}

/// Whether the BEGIN or END line next to the lines `start..end` says that they
/// are something else than a private key, such as a certificate.
fn is_public_block(b: &[u8], start: usize, end: usize) -> bool {
    const PRIVATE: &[u8] = b"PRIVATE KEY";
    let is_private = |line: &[u8]| line.windows(PRIVATE.len()).any(|w| w == PRIVATE);
    let next = b.get(end + 1..).unwrap_or_default();
    let next = next[..line_end(next, 0)].trim_ascii();
    if next.starts_with(b"-----END ") {
        return !is_private(next);
    }
    let before = &b[..start.saturating_sub(1)];
    let line = before
        .iter()
        .rposition(|&c| c == b'\n')
        .map_or(0, |n| n + 1);
    let previous = before[line..].trim_ascii();
    previous.starts_with(PEM_BEGIN.as_bytes()) && !is_private(previous)
}

/// The end of the token with a known prefix that starts at `i`.
fn token_end(b: &[u8], i: usize) -> Option<usize> {
    const MIN: usize = 16;
    const NEAR: usize = 64;
    fn is_token(c: u8) -> bool {
        is_word(c) || c == b'.'
    }
    if !matches!(b[i], b'g' | b'x' | b's' | b'r' | b'n' | b'h' | b'e' | b'A') {
        return None;
    }
    let glued = i > 0 && b[i - 1].is_ascii_alphanumeric() && !after_escape(b, i);
    let rest = &b[i..];
    let body = |prefixes: &[&str]| {
        let prefix = prefixes.iter().find(|p| rest.starts_with(p.as_bytes()))?;
        Some(&rest[prefix.len()..])
    };
    // The start of the token after its prefix, bounded to keep the scan linear.
    let near = |body: &[u8]| count(&body[..body.len().min(NEAR)], is_token);
    let has_digit = |token: &[u8]| token.iter().any(u8::is_ascii_digit);
    let end = |body: &[u8], accept: fn(u8) -> bool| b.len() - body.len() + count(body, accept);

    if let Some(body) = body(&PREFIXES) {
        let token = &body[..near(body)];
        let found = token.len() >= MIN && (!glued || has_digit(token));
        return found.then(|| end(body, is_token));
    }
    if let Some(body) = body(&AWS_PREFIXES) {
        let is_id = |c: u8| c.is_ascii_uppercase() || c.is_ascii_digit();
        let near = &body[..body.len().min(MIN)];
        return (count(near, is_id) == MIN).then(|| end(body, is_id));
    }
    let body = body(&WORD_PREFIXES)?;
    let token = &body[..near(body)];
    (!glued && token.len() >= MIN && has_digit(token)).then(|| end(body, is_token))
}

/// The end of the `user:password` that starts at `i`, after a `://`.
fn userinfo_end(b: &[u8], i: usize) -> Option<usize> {
    if !b[..i].ends_with(b"://") {
        return None;
    }
    let host = &b[i..];
    let host = &host[..count(host, |c| {
        !c.is_ascii_whitespace() && !is_quote(c) && !matches!(c, b'/' | b'?' | b'#')
    })];
    let at = host.iter().rposition(|&c| c == b'@')?;
    (at > 0 && &host[..at] != b"git").then_some(i + at)
}

fn is_key(name: &str) -> bool {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    KEY_PARTS.iter().any(|k| name.contains(k)) || KEY_ENDS.iter().any(|k| stem.ends_with(k))
}

/// The secret that the word at `start..end` announces: `password=x`,
/// `"token": "x"`, `--api-key x`, `Cookie: x`, `Bearer x`.
fn secret_after(b: &[u8], lower: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let at = |i: usize| b.get(i).copied().unwrap_or(b'\n');
    let word = &lower[start..end];
    let mut i = end + opening(b, end);
    let quoted = i > end;
    if quoted && at(i) == b']' {
        i += 1; // env["TOKEN"] = "x"
    }
    let next = skip_blanks(b, i);
    if at(next) == b'=' || (at(next) == b':' && at(next + 1) != b':') {
        // Also `==`, `:=` and `=>`.
        let from = next + 1;
        let from = skip_blanks(b, from + count(&b[from..], |c| matches!(c, b'=' | b'>')));
        if HEADER_ENDS.iter().any(|h| word.ends_with(h)) {
            if quoted && opening(b, from) > 0 {
                return value(b, lower, from);
            }
            return Some((from, line_end(b, from))).filter(|(from, end)| end > from);
        }
        return if is_key(word) {
            value(b, lower, from)
        } else {
            None
        };
    }
    if quoted || next == end {
        return None;
    }
    if word.starts_with("--") && at(next) != b'-' && is_key(word) {
        return value(b, lower, next);
    }
    let len = count(&b[next..], |c| !c.is_ascii_whitespace() && !is_quote(c));
    (word.ends_with("bearer") && len >= 8).then_some((next, next + len))
}

/// Length of the opening quote at `i`: 2 for one escaped with a backslash.
fn opening(b: &[u8], i: usize) -> usize {
    match (b.get(i), b.get(i + 1)) {
        (Some(&c), _) if is_quote(c) => 1,
        (Some(b'\\'), Some(&c)) if is_quote(c) => 2,
        _ => 0,
    }
}

/// The value at `i`, without its quotes. An unquoted one ends at a blank, a
/// quote or `&`, but goes on where the secret comes after that: `Bearer x`,
/// `Some("x")`, `str = "x"`.
fn value(b: &[u8], lower: &str, i: usize) -> Option<(usize, usize)> {
    let start = i + opening(b, i);
    let (mut i, mut end) = (i, start);
    while i < b.len() && b[i] != b'\n' {
        let open = opening(b, i);
        if open > 0 {
            end = closing(b, i, open);
            break;
        }
        end = i
            + 1
            + count(&b[i + 1..], |c| {
                !c.is_ascii_whitespace() && !matches!(c, b'"' | b'\'' | b'&')
            });
        let next = skip_blanks(b, end);
        i = if SCHEMES.contains(&&lower[i..end]) {
            next
        } else if opening(b, end) > 0 && (end == i + 1 || matches!(b[end - 1], b'(' | b'[' | b'{'))
        {
            end
        } else if b.get(next) == Some(&b'=') {
            skip_blanks(b, next + 1)
        } else {
            break;
        };
    }
    (end > start).then_some((start, end))
}

/// Where the text in the quote at `i` ends: before its closing quote, or at
/// the end of the line.
fn closing(b: &[u8], i: usize, open: usize) -> usize {
    let quote = b[i + open - 1];
    let from = i + open;
    if open == 1 && b[from..].starts_with(&[quote, quote]) {
        return line_end(b, from); // """x"""
    }
    let mut backslashes = 0;
    // Don't look for the end of the line first: a line of many quoted values
    // would be read once for each of them.
    for (at, &c) in b.iter().enumerate().skip(from) {
        if c == b'\n' {
            return at;
        }
        if c == b'\\' {
            backslashes += 1;
            continue;
        }
        if c == quote && open == 2 && backslashes <= 1 {
            return at - backslashes;
        }
        if c == quote && open == 1 && backslashes % 2 == 0 {
            return at;
        }
        backslashes = 0;
    }
    b.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    // Fake secrets are put together at run time, so that push protection does
    // not take this file for a leak.
    fn github() -> String {
        format!("ghp_{}", "a1B2".repeat(9))
    }
    fn aws_id() -> String {
        format!("AKIA{}", "Q7".repeat(8))
    }
    fn aws_secret() -> String {
        "aB3/x".repeat(8)
    }
    fn pem(lines: usize) -> String {
        let body = "MIIEpAIBAAKCAQEA\n".repeat(lines);
        format!("{PEM_BEGIN}RSA PRIVATE KEY-----\n{body}-----END RSA PRIVATE KEY-----")
    }

    const MAIN: &str = "05cebc4d3f1a2b3c4d5e6f708192a3b4c5d6e7f8";
    const HEAD: &str = "a2283e10987654321fedcba0987654321fedcba0";

    fn report(stage: Stage) -> Report {
        let mut r = Report::new(stage);
        r.set_main(MAIN);
        r.set_head(HEAD);
        r
    }

    fn assert_safe(md: &str) {
        assert!(md.len() <= MAX_BYTES, "{} bytes", md.len());
        assert!(md.lines().count() <= MAX_LINES, "{md}");
        let fences = md.lines().filter(|l| l.trim_start().starts_with("```"));
        assert!(matches!(fences.count(), 0 | 2), "{md}");
        let mentions = |w: (char, char)| w.0 == '@' && w.1.is_alphanumeric();
        assert!(!md.chars().zip(md.chars().skip(1)).any(mentions), "{md}");
    }

    #[test]
    fn every_stage_as_markdown_and_json() {
        let mut conflict = report(Stage::Conflict);
        conflict.set_clash(Some(12), Some("parse_config"));
        let mut semantic = report(Stage::SemanticCheck);
        semantic.set_clash(None, Some("load"));
        semantic.set_log("load() now takes 2 arguments\n");
        let mut quick = Report::new(Stage::Quick);
        quick.set_log("error: expected `;`\n  --> src/a.rs:3:9\n\n");
        let mut tests = report(Stage::Tests);
        tests.add_test(
            "a::b",
            "\npanicked at src/a.rs:3\n\nleft: 1\nright: 2\nnote",
        );
        tests.add_test("c", "");
        tests.set_log("2 failed");
        let mut timeout = Report::new(Stage::Timeout);
        timeout.set_head(HEAD);
        timeout.set_clash(Some(7), None);

        let commits = format!("main `{MAIN}`, PR head `{HEAD}`\n");
        let ids = format!("  \"main\": \"{MAIN}\",\n  \"head\": \"{HEAD}\"\n}}\n");
        let table = [
            (
                conflict,
                format!("**Merge conflict with main**\n\nClashes with PR #12 in `parse_config`\n\n{commits}"),
                format!("{{\n  \"stage\": \"conflict\",\n  \"clash\": {{\n    \"pr\": 12,\n    \"function\": \"parse_config\"\n  }},\n  \"tests\": [],\n  \"tests_omitted\": 0,\n  \"log\": \"\",\n  \"log_cut\": false,\n{ids}"),
            ),
            (
                semantic,
                format!("**Semantic check failed after merging main**\n\nClashes with `load`\n\n```text\nload() now takes 2 arguments\n```\n\n{commits}"),
                format!("{{\n  \"stage\": \"semantic-check\",\n  \"clash\": {{\n    \"function\": \"load\"\n  }},\n  \"tests\": [],\n  \"tests_omitted\": 0,\n  \"log\": \"load() now takes 2 arguments\",\n  \"log_cut\": false,\n{ids}"),
            ),
            (
                quick,
                "**Quick checks failed after merging main**\n\n```text\nerror: expected `;`\n  --> src/a.rs:3:9\n```\n".to_string(),
                "{\n  \"stage\": \"quick\",\n  \"tests\": [],\n  \"tests_omitted\": 0,\n  \"log\": \"error: expected `;`\\n  --> src/a.rs:3:9\",\n  \"log_cut\": false\n}\n".to_string(),
            ),
            (
                tests,
                format!("**Tests failed after merging main**\n\n- `a::b`\n  - `panicked at src/a.rs:3`\n  - `left: 1`\n  - `right: 2`\n- `c`\n\n```text\n2 failed\n```\n\n{commits}"),
                format!("{{\n  \"stage\": \"tests\",\n  \"tests\": [\n    {{\n      \"name\": \"a::b\",\n      \"errors\": [\n        \"panicked at src/a.rs:3\",\n        \"left: 1\",\n        \"right: 2\"\n      ]\n    }},\n    {{\n      \"name\": \"c\"\n    }}\n  ],\n  \"tests_omitted\": 0,\n  \"log\": \"2 failed\",\n  \"log_cut\": false,\n{ids}"),
            ),
            (
                timeout,
                format!("**Checks timed out after merging main**\n\nClashes with PR #7\n\nPR head `{HEAD}`\n"),
                format!("{{\n  \"stage\": \"timeout\",\n  \"clash\": {{\n    \"pr\": 7\n  }},\n  \"tests\": [],\n  \"tests_omitted\": 0,\n  \"log\": \"\",\n  \"log_cut\": false,\n  \"head\": \"{HEAD}\"\n}}\n"),
            ),
        ];
        for (report, markdown, json) in table {
            assert_eq!(report.to_markdown(), markdown);
            assert_eq!(report.to_json(), json);
            assert_eq!(Report::from_json(&json).unwrap(), report);
        }
    }

    #[test]
    fn secrets_are_removed() {
        let (gh, id, aws) = (github(), aws_id(), aws_secret());
        let long = pem(400);
        let jwt = format!("eyJ{}.eyJ{}.sig-1", "hbGci1".repeat(4), "zdWIi2".repeat(4));
        let sk = format!("sk-{}", "proj4-".repeat(5));
        let stripe = format!("sk_test_{}", "a1B2".repeat(6));
        let slack = format!("xapp-{}", "1-A0-".repeat(6));
        // Put together at run time, like the tokens: scanners flag the literal.
        let pw = "hunter2";
        let flag = ["--api", "key"].join("-");
        let flag_left = format!("run {flag} [redacted] ok");
        let private = ["--private", "key"].join("-");
        let private_left = format!("run {private} [redacted] ok");
        // Input, a piece of the secret, and what is left (if it is worth pinning).
        let table: Vec<(String, &str, &str)> = vec![
            (
                format!("push {gh} failed"),
                "a1B2",
                "push [redacted] failed",
            ),
            (format!("x\\n{gh}"), "a1B2", "x\\n[redacted]"),
            (format!("x{gh} end"), "a1B2", "x[redacted] end"),
            (format!("key {stripe} end"), "a1B2", "key [redacted] end"),
            (format!("key {slack} end"), "1-A0", "key [redacted] end"),
            (
                format!("privateKey: '{pw}'"),
                pw,
                "privateKey: '[redacted]'",
            ),
            (
                format!("accessKey = \"{pw}\""),
                pw,
                "accessKey = \"[redacted]\"",
            ),
            (format!("AccountKey={pw}"), pw, "AccountKey=[redacted]"),
            (format!("id {id}."), "Q7Q7", "id [redacted]."),
            (format!("key {aws} end"), "aB3", "key [redacted] end"),
            (format!("key\\n{aws} end"), "aB3", "key\\n[redacted] end"),
            (format!("jwt {jwt} end"), "hbGci1", "jwt [redacted] end"),
            (format!("key {sk} end"), "proj4", "key [redacted] end"),
            (format!("key\\n{sk} end"), "proj4", "key\\n[redacted] end"),
            (
                format!("{gh}_password=hunter2"),
                "a1B2",
                "[redacted]=[redacted]",
            ),
            ("Bearer abc.def-123".into(), "def", "Bearer [redacted]"),
            (
                "\"bearer abcdef123\"}".into(),
                "abc",
                "\"bearer [redacted]\"}",
            ),
            (
                "Authorization: Basic a b".into(),
                "a b",
                "Authorization: [redacted]",
            ),
            (
                "{\"Authorization\": \"Bearer x9\", \"a\": 1}".into(),
                "x9",
                "{\"Authorization\": \"[redacted]\", \"a\": 1}",
            ),
            (
                "set-cookie: a=1; b=2\nok".into(),
                "b=2",
                "set-cookie: [redacted]\nok",
            ),
            (
                "DB_PASSWORD=hunter2 ok".into(),
                "hunter2",
                "DB_PASSWORD=[redacted] ok",
            ),
            (
                "{\"password\": \"hun ter2\", 1}".into(),
                "ter2",
                "{\"password\": \"[redacted]\", 1}",
            ),
            (
                r#"\"password\": \"hun ter2\", 1"#.into(),
                "ter2",
                r#"\"password\": \"[redacted]\", 1"#,
            ),
            (
                r#"\"password\": \"hun\\\"ter2\", 1"#.into(),
                "ter2",
                r#"\"password\": \"[redacted]\", 1"#,
            ),
            (
                r#"password="hun\"ter2" ok"#.into(),
                "ter2",
                r#"password="[redacted]" ok"#,
            ),
            ("password = \"\"\"hunter2\"\"\"".into(), "hunter2", ""),
            (
                "password == 'hunter2'".into(),
                "hunter2",
                "password == '[redacted]'",
            ),
            ("password: Some(\"hunter2\")".into(), "hunter2", ""),
            (
                "let password: &'static str = \"hunter2\";".into(),
                "hunter2",
                "",
            ),
            ("password: str = \"hunter2\"".into(), "hunter2", ""),
            (
                "env[\"API_TOKEN\"] = \"hunter2\"".into(),
                "hunter2",
                "env[\"API_TOKEN\"] = \"[redacted]\"",
            ),
            ("token: Bearer x9 ok".into(), "x9", "token: [redacted] ok"),
            (format!("run {flag} {pw} ok"), pw, flag_left.as_str()),
            (format!("run {private} {pw} ok"), pw, private_left.as_str()),
            (format!("DB_PASS={pw} ok"), pw, "DB_PASS=[redacted] ok"),
            (
                format!("run --db-pass {pw} ok"),
                pw,
                "run --db-pass [redacted] ok",
            ),
            (format!("MYSQL_PWD={pw} ok"), pw, "MYSQL_PWD=[redacted] ok"),
            (format!("bearer: {pw} ok"), pw, "bearer: [redacted] ok"),
            (
                "?access_token=hunter2&a=1".into(),
                "hunter2",
                "?access_token=[redacted]&a=1",
            ),
            (
                "api_key_2: hunter2".into(),
                "hunter2",
                "api_key_2: [redacted]",
            ),
            (
                "postgres://me:hunter2@db/x".into(),
                "hunter2",
                "postgres://[redacted]@db/x",
            ),
            (format!("a\n{long}\nb"), "MIIE", "a\n[redacted]\nb"),
            (
                format!("private_key: {long}\nb"),
                "MIIE",
                "private_key: [redacted]\nb",
            ),
            (
                format!("\"private_key\": \"{long}\"\nb"),
                "MIIE",
                "\"private_key\": \"[redacted]\"\nb",
            ),
            (
                format!("{PEM_BEGIN}PRIVATE KEY-----\nMIIE\nabc"),
                "MIIE",
                "[redacted]",
            ),
            // Split or hidden by what gets stripped.
            (format!("ghp_a1B2\x1b[1m{}", &gh[8..]), "a1B2", "[redacted]"),
            (
                format!("ghp_a1B2\u{200b}{}", &gh[8..]),
                "a1B2",
                "[redacted]",
            ),
            (format!("ghp_a1B2\x08{}", &gh[8..]), "a1B2", "[redacted]"),
            (format!("\x1b{gh}"), "a1B2", "[redacted]"),
            (format!("\x1b[{gh}"), "a1B2", "[redacted]"),
            (
                "\x1bpassword=hunter2".into(),
                "hunter2",
                "password=[redacted]",
            ),
            (format!("\x1b{long}"), "MIIE", "[redacted]"),
            (
                "password=\x1b[32mhunter2\x1b[0m ok".into(),
                "hunter2",
                "password=[redacted] ok",
            ),
        ];
        for (input, secret, left) in &table {
            let cleaned = clean(input);
            assert!(!cleaned.contains(secret), "{input:?} -> {cleaned:?}");
            if !left.is_empty() {
                assert_eq!(&cleaned, left, "{input:?}");
            }
            let mut r = Report::new(Stage::Tests);
            r.set_log(input);
            r.add_test(input, input);
            r.set_clash(None, Some(input));
            r.set_main(input);
            for text in [r.to_markdown(), r.to_json()] {
                assert!(!text.contains(secret), "{input:?} -> {text}");
            }
        }
    }

    #[test]
    fn ordinary_text_stays() {
        for text in [
            MAIN,
            "expected Token::Ident, found Token::Eof",
            "test task-runner-integration-tests-2 failed",
            "test password::tests::rejects_short_ones ... FAILED",
            "test highs_and_lows_are_reported ... FAILED",
            "test network_live_reload_restarts_all ... FAILED",
            "--- FAIL: TestKeyJSONRoundTripsCorrectly (0.00s)",
            "test task_test_something_long_name_2 ... FAILED",
            "src/secret.rs:12:4: error",
            "clone https://github.com/a/b and ssh://git@github.com/a/b",
            "max_tokens: 100",
            "PWD=/home/me/repo",
            "pass: 3, fail: 1",
            "test valid_fixtures_pass ... ok",
            "-----BEGIN CERTIFICATE-----",
            "\tindented é 漢字",
        ] {
            assert_eq!(clean(text), text);
        }
        assert_eq!(clean("a\r\nb\rc\x1b[31md\x07"), "a\nb\ncd");
    }

    /// A full line of a made-up key, as wide as `openssl` writes it.
    fn line64() -> String {
        "aB3x".repeat(16)
    }
    /// The same for `ssh-keygen`.
    fn line70() -> String {
        "aB3xY".repeat(14)
    }
    fn block(line: &str, lines: usize) -> String {
        vec![line; lines].join("\n")
    }

    #[test]
    fn key_fragments_are_removed() {
        let (openssl, ssh) = (line64(), line70());
        let five = block(&openssl, 5);
        let two = block(&openssl, 2);
        let short = "aB3x".repeat(9);
        let table = [
            (format!("a\n{five}\nb"), "a\n[redacted]\nb"),
            (format!("a\n{}\nb", block(&ssh, 5)), "a\n[redacted]\nb"),
            (format!("a\n{five}\naB3xaB==\nb"), "a\n[redacted]\nb"),
            // A P-256 key, the shortest.
            (format!("a\n{two}\n{short}\nb"), "a\n[redacted]\nb"),
            (five.clone(), "[redacted]"),
            (format!("{five}\n"), "[redacted]\n"),
            (
                format!("a\n  {}\nb", five.replace('\n', "\n  ")),
                "a\n[redacted]\nb",
            ),
            (
                format!("a\r\n{}\r\nb", five.replace('\n', "\r\n")),
                "a\n[redacted]\nb",
            ),
            (
                format!(
                    "a\n\x1b[31m{}\x1b[0m\nb",
                    five.replace('\n', "\x1b[0m\n\x1b[31m")
                ),
                "a\n[redacted]\nb",
            ),
            (
                format!("a\neyJx{}\n{five}\nb", &openssl[4..]),
                "a\n[redacted]\nb",
            ),
            (format!("a\n{five}\nFAIL\nb"), "a\n[redacted]\nFAIL\nb"),
            // The first line is cut: the whole lines after it still go.
            (format!("xY\n{five}\nb"), "xY\n[redacted]\nb"),
            (
                format!("a\n{five}\n-----END RSA PRIVATE KEY-----\nb"),
                "a\n[redacted]\n-----END RSA PRIVATE KEY-----\nb",
            ),
        ];
        for (input, left) in &table {
            assert_eq!(&clean(input), left, "{input:?}");
            let mut r = Report::new(Stage::Tests);
            r.set_log(input);
            r.add_test(input, input);
            for text in [r.to_markdown(), r.to_json()] {
                assert!(!text.contains("aB3x"), "{input:?} -> {text}");
                assert!(text.contains(REDACTED), "{input:?} -> {text}");
            }
        }
    }

    #[test]
    fn other_base64_and_tables_stay() {
        let line = line64();
        let sha256 = "0a9f".repeat(16);
        let body = block(&line, 20);
        let begin = format!("{PEM_BEGIN}CERTIFICATE-----");
        let end = "-----END CERTIFICATE-----";
        for text in [
            line.clone(),
            block(&line, 2),
            sha256.clone(),
            block(&sha256, 10),
            block(&sha256.to_uppercase(), 10),
            format!(
                "a\n//# sourceMappingURL=data:application/json;base64,{}\nb",
                line.repeat(20)
            ),
            block("apple", 5),
            block(&"word".repeat(16), 5),
            block(&"WordName".repeat(8), 5),
            block(&"aB3x".repeat(19), 5),
            format!("a\n{begin}\n{body}\n{end}\nb"),
            format!("a\n{begin}\n{body}"),
            format!("{body}\n{end}\nb"),
        ] {
            assert_eq!(clean(&text), text);
        }
    }

    #[test]
    fn many_base64_lines_stay_linear() {
        // 1 MB is enough to make a scan that is not linear take minutes.
        const MB: usize = 1 << 20;
        let line = line64() + "\n";
        let fill = |piece: &str| piece.repeat(MB / piece.len());
        assert_eq!(clean(&fill(&line)), "[redacted]\n");
        for text in [
            fill(&("WordName".repeat(8) + "\n")),
            fill(&format!("{}\n", &line[..63])),
            fill(&format!("{line}{line}\n")),
            format!("{PEM_BEGIN}CERTIFICATE-----\n{}", fill(&line)),
        ] {
            assert!(clean(&text) == text, "{:?}", &text[..80]);
        }
    }

    #[test]
    fn text_cannot_break_out_or_mention() {
        let hostile = "```\n`````\n~~~\n@name cc @org/team\n# x ``` @a";
        let mut r = Report::new(Stage::Tests);
        r.set_log(hostile);
        r.add_test(hostile, hostile);
        r.add_test(" \n ", "`");
        r.set_clash(Some(1), Some(hostile));
        r.set_main("`@name`");
        let md = r.to_markdown();
        assert_safe(&md);
        assert_eq!(md.lines().filter(|l| l.starts_with("```")).count(), 2);
        assert!(md.contains("- `(unnamed)`\n  - `'`\n"), "{md}");
        assert!(md.contains("@\u{200b}name"), "{md}");
        assert!(r.to_json().contains("@name"), "JSON is not Markdown");

        let json = serde_json::json!({
            "stage": "tests",
            "log": format!("```\n@name\n{}\n\x1b[31m", github()),
            "tests": [{"name": "`` @name\n```", "errors": ["```", "a\nb"]}],
            "tests_omitted": usize::MAX,
        });
        let md = Report::from_json(&json.to_string()).unwrap().to_markdown();
        assert_safe(&md);
        assert!(!md.contains("a1B2") && !md.contains('\x1b'), "{md}");
    }

    #[test]
    fn a_huge_log_stays_small() {
        // 1 MB is enough to make a scan that is not linear take minutes.
        const MB: usize = 1 << 20;
        for (size, piece, end) in [
            (10 * MB, "a line of the log\n", "the end"),
            (10 * MB, "x", "the end"),
            (10 * MB, "é", ""),
            (MB, "sk-", ""),
            (MB, "password=\"", ""),
            (MB, "@a```", ""),
            (MB, "-----BEGIN ", ""),
            (MB, "-----BEGIN PRIVATE KEY", ""),
            (MB, "password='' ", ""),
            (MB, "token: x = ", ""),
            (MB, "https://a:b", ""),
            (MB, "\x1b[", ""),
            (MB, "\x1b]", ""),
        ] {
            let mut r = report(Stage::Tests);
            r.set_log(&(piece.repeat(size / piece.len()) + end));
            assert!(r.log().len() <= MAX_BYTES, "{piece:?}");
            assert!(r.log().ends_with(end), "{piece:?}");
            let md = r.to_markdown();
            assert_safe(&md);
            if !end.is_empty() {
                assert!(r.log_cut());
                assert!(md.contains("```text\n…\n"), "{md}");
                assert!(md.contains("the end\n```\n"), "{md}");
            }
        }
    }

    #[test]
    fn many_tests_and_a_long_log_fit() {
        let mut r = report(Stage::Tests);
        for n in 0..50 {
            r.add_test(
                &format!("t{n}"),
                &format!("{}\n", "@é".repeat(500)).repeat(9),
            );
        }
        r.set_clash(Some(u64::MAX), Some(&"@é".repeat(500)));
        r.set_log(&"line\n".repeat(5000));
        assert_eq!((r.tests().len(), r.tests_omitted()), (10, 40));
        assert_eq!(r.tests()[0].errors().len(), 3);
        let md = r.to_markdown();
        assert_safe(&md);
        assert!(md.contains(" more\n") && md.contains("line\n```"), "{md}");

        // Short errors: five tests are named, and the log fills all 40 lines.
        let mut r = report(Stage::Tests);
        for n in 0..50 {
            r.add_test(&format!("t{n}"), "a\nb\nc\nd");
        }
        r.set_log(&"line\n".repeat(5000));
        let md = r.to_markdown();
        assert!(md.contains("- `t4`\n") && md.contains("- and 45 more\n"));
        assert_eq!(md.lines().count(), MAX_LINES);
    }

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Arbitrary text mixed with everything the module looks for.
    fn noise() -> impl Strategy<Value = String> {
        let known = prop::sample::select(vec![
            "\x1b",
            "\x1b[",
            "\x1b]0;",
            "\x07",
            "\n",
            "\r",
            " ",
            "\\",
            "\\n",
            "\"",
            "\\\"",
            "'",
            "`",
            "```",
            "@",
            "@a",
            "é",
            "İ",
            "\u{200b}",
            "=",
            ":",
            "://",
            "&",
            "/",
            "--",
            "password",
            "password=",
            "\"secret\": \"",
            "token: Bearer ",
            "bearer ",
            "Cookie: ",
            "ghp_",
            "sk-",
            "eyJ",
            "AKIA",
            "-----BEGIN ",
            "-----BEGIN PRIVATE KEY-----",
            "-----END",
            "-----",
            "x",
            "line of text\n",
            "aB3/x",
            "Some(",
        ]);
        let piece = prop_oneof![
            4 => known.prop_map(str::to_string),
            1 => any::<char>().prop_map(String::from),
            1 => (1..200usize).prop_map(|n| "é@`".repeat(n)),
        ];
        prop::collection::vec(piece, 0..40).prop_map(|v| v.concat())
    }

    fn stage() -> impl Strategy<Value = Stage> {
        use Stage::*;
        prop::sample::select(vec![Conflict, SemanticCheck, Quick, Tests, Timeout])
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn any_input_gives_a_small_safe_report(
            stage in stage(), before in noise(), after in noise(), other in noise(), n in 0..13usize,
        ) {
            let text = format!("{before}{}{after}", github());
            let mut r = Report::new(stage);
            r.set_log(&text);
            for _ in 0..n {
                r.add_test(&text, &text);
            }
            r.set_clash(None, Some(&text));
            r.set_main(&other);
            r.set_head(&text);
            prop_assert!(r.log().len() <= MAX_BYTES);
            let (md, json) = (r.to_markdown(), r.to_json());
            assert_safe(&md);
            prop_assert!(!md.contains("a1B2"), "{}", md);
            prop_assert!(!json.contains("a1B2"), "{}", json);
            prop_assert_eq!(Report::from_json(&json).unwrap(), r);
        }

        #[test]
        fn reading_json_never_panics(text in noise(), log in noise(), omitted in any::<usize>()) {
            let _ = Report::from_json(&text);
            let json = serde_json::json!({
                "stage": "quick",
                "log": log,
                "tests": vec![serde_json::json!({"name": text, "errors": [log, text]}); 12],
                "tests_omitted": omitted,
                "clash": {"function": text},
                "head": log,
            });
            assert_safe(&Report::from_json(&json.to_string()).unwrap().to_markdown());
        }
    }
}
