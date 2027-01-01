//! `yonk audit`: list, filter and verify the audit log of agent merges
//! (bead yonk-mub.7). The log itself lives in [`yonk_core::audit`]:
//! `<git-common-dir>/yonk/audit.jsonl`, a SHA-256 hash chain.
//!
//! - `yonk audit [--since T] [--until T] [--agent A] [--path P] [--kind K] [--limit N] [--json]`
//!   lists matching records, oldest first. Listing verifies the chain first,
//!   so a tampered log is an error, never a silently wrong answer.
//! - `yonk audit verify` checks the hash chain end to end and exits 1,
//!   naming the first bad record, when it is broken. It also checks the
//!   head anchored outside the log in the git ref `refs/yonk/audit-head`
//!   (bead yonk-ocuk), so a full rewrite of the file is caught too.
//!   With `--log FILE --partial` the file may start at any record, as an
//!   export of a period does.
//! - `--remote NAME` reads the log `yonk queue run --remote NAME --record`
//!   keeps in the ref `refs/yonk/audit` there ([`yonk_core::queue::audit_ref`]).

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use yonk_core::audit::{AuditError, AuditLog, EventKind, Query, Sealed, VerifyReport, ANCHOR_REF};
use yonk_core::queue::audit_ref::{RefLog, AUDIT_REF};
use yonk_core::queue::git::Git;

#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct AuditArgs {
    #[command(subcommand)]
    pub command: Option<AuditCmd>,
    #[command(flatten)]
    pub list: ListArgs,
}

#[derive(Subcommand, Debug)]
pub enum AuditCmd {
    /// Check the hash chain end to end, and the head anchored in the git ref refs/yonk/audit-head (catches a full rewrite); exits 1 and names the first bad record if it is broken.
    Verify(VerifyArgs),
}

#[derive(Args, Debug)]
pub struct ListArgs {
    /// Only records at or after this time: unix seconds, a UTC date
    /// (`2026-12-01`, `2026-12-01T09:30:00Z`) or an age (`90m`, `24h`, `7d`, `2w`).
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    /// Only records before this time (same formats as --since).
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,
    /// Only records by this agent (or, for collisions, involving it).
    #[arg(long, value_name = "AGENT")]
    pub agent: Option<String>,
    /// Only records touching this file, or any file under this directory.
    #[arg(long, value_name = "PATH")]
    pub path: Option<String>,
    /// Only records of this kind: landing, merge or collision.
    #[arg(long, value_name = "KIND", value_parser = parse_kind)]
    pub kind: Option<EventKind>,
    /// Keep only the newest N matches.
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
    /// Print one `yonk/audit` JSON document: the stored records, hashes included, under `records`.
    #[arg(long)]
    pub json: bool,
    /// Read this log file instead of the repo's `<git-common-dir>/yonk/audit.jsonl`.
    #[arg(long, value_name = "FILE", conflicts_with = "remote")]
    pub log: Option<PathBuf>,
    /// Read the log that `yonk queue run --record` keeps on this remote, in `refs/yonk/audit`.
    #[arg(long, value_name = "REMOTE")]
    pub remote: Option<String>,
}

#[derive(Args, Debug)]
pub struct VerifyArgs {
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// Verify this log file instead of the repo's `<git-common-dir>/yonk/audit.jsonl`.
    #[arg(long, value_name = "FILE", conflicts_with = "remote")]
    pub log: Option<PathBuf>,
    /// Verify the log that `yonk queue run --record` keeps on this remote, in `refs/yonk/audit`,
    /// also against its history and what this clone saw there before.
    #[arg(long, value_name = "REMOTE")]
    pub remote: Option<String>,
    /// With --log: the file may start at any record, like an export of a period. Hashes, chain and
    /// sequence numbers are checked from its first record on; nothing before it is.
    #[arg(long, requires = "log", conflicts_with = "remote")]
    pub partial: bool,
}

fn parse_kind(s: &str) -> std::result::Result<EventKind, String> {
    match s {
        "landing" => Ok(EventKind::Landing),
        "merge" => Ok(EventKind::Merge),
        "collision" => Ok(EventKind::Collision),
        _ => Err(format!(
            "unknown kind `{s}` (expected landing, merge or collision)"
        )),
    }
}

pub fn run(args: AuditArgs) -> Result<ExitCode> {
    match args.command {
        Some(AuditCmd::Verify(v)) => verify(v),
        None => list(args.list),
    }
}

fn open_log(explicit: Option<PathBuf>) -> Result<AuditLog> {
    if let Some(file) = explicit {
        return Ok(AuditLog::at(file));
    }
    let cwd = std::env::current_dir().context("reading current directory")?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let dir = yonk_core::stats::find_git_common_dir(
        &cwd,
        env("GIT_COMMON_DIR").as_deref(),
        env("GIT_DIR").as_deref(),
    )
    .context("not inside a git repository (pass --log FILE to read a log directly)")?;
    Ok(AuditLog::for_git_dir(&dir))
}

/// The log to read: a file, or the one on a remote.
enum Source {
    File(AuditLog),
    Remote(Git, String),
}

impl Source {
    fn open(file: Option<PathBuf>, remote: Option<String>) -> Result<Source> {
        let Some(remote) = remote else {
            return Ok(Source::File(open_log(file)?));
        };
        let repo = std::env::current_dir().context("reading current directory")?;
        Ok(Source::Remote(Git { repo }, remote))
    }

    fn place(&self) -> String {
        match self {
            Source::File(log) => log.path().display().to_string(),
            Source::Remote(git, remote) => RefLog::new(git, remote).place(),
        }
    }

    fn query(&self, q: &Query) -> std::result::Result<Vec<Sealed>, AuditError> {
        match self {
            Source::File(log) => log.query(q),
            Source::Remote(git, remote) => RefLog::new(git, remote).query(q),
        }
    }

    fn verify(&self) -> std::result::Result<VerifyReport, AuditError> {
        match self {
            Source::File(log) => log.verify(),
            Source::Remote(git, remote) => RefLog::new(git, remote).verify(),
        }
    }

    /// The ref that anchors the log.
    fn anchor_ref(&self) -> &'static str {
        match self {
            Source::File(_) => ANCHOR_REF,
            Source::Remote(..) => AUDIT_REF,
        }
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn list(args: ListArgs) -> Result<ExitCode> {
    let now = now();
    let since = args
        .since
        .as_deref()
        .map(|s| parse_time(s, now).with_context(|| format!("bad --since `{s}`")))
        .transpose()?;
    let until = args
        .until
        .as_deref()
        .map(|s| parse_time(s, now).with_context(|| format!("bad --until `{s}`")))
        .transpose()?;
    let log = Source::open(args.log, args.remote)?;
    let q = Query {
        kind: args.kind,
        agent: args.agent,
        since,
        until,
        ..Query::default()
    };
    let mut hits: Vec<Sealed> = log.query(&q).map_err(|e| match e {
        // Not about what the log holds: its cause says more.
        e @ AuditError::Ref(..) => anyhow::Error::from(e),
        e => anyhow::anyhow!("{e} (run `yonk audit verify` for details)"),
    })?;
    if let Some(p) = args.path.as_deref() {
        hits.retain(|r| r.entry.files.iter().any(|f| path_matches(f, p)));
    }
    if let Some(n) = args.limit {
        let drop = hits.len().saturating_sub(n);
        hits.drain(..drop);
    }
    if args.json {
        // An object, not a bare array, so it can carry the envelope (bead
        // yonk-4x6b): the records are under `records`.
        let doc = crate::json_out::stamp(
            "audit",
            serde_json::json!({ "records": serde_json::to_value(&hits)? }),
        );
        println!("{}", serde_json::to_string_pretty(&doc)?);
    } else if hits.is_empty() {
        println!("no audit records match ({})", log.place());
    } else {
        let mut out = String::new();
        for r in &hits {
            render_record(r, &mut out);
        }
        print!("{out}");
    }
    Ok(ExitCode::SUCCESS)
}

/// `file` is `p` itself, or sits under directory `p`.
fn path_matches(file: &str, p: &str) -> bool {
    let p = p.trim_start_matches("./").trim_end_matches('/');
    if p.is_empty() {
        return true;
    }
    let file = file.trim_start_matches("./");
    file == p || file.strip_prefix(p).is_some_and(|r| r.starts_with('/'))
}

fn kind_name(k: EventKind) -> &'static str {
    match k {
        EventKind::Landing => "landing",
        EventKind::Merge => "merge",
        EventKind::Collision => "collision",
    }
}

fn render_record(r: &Sealed, out: &mut String) {
    use std::fmt::Write;
    let e = &r.entry;
    let _ = write!(
        out,
        "#{:<4} {}  {:<9} {}",
        r.seq,
        format_time(e.time),
        kind_name(e.kind),
        e.agent
    );
    if !e.other_agent.is_empty() {
        let _ = write!(out, " vs {}", e.other_agent);
    }
    if !e.branch.is_empty() || !e.target.is_empty() {
        let _ = write!(out, "  {} -> {}", e.branch, e.target);
    }
    if let Some(pr) = e.pr {
        let _ = write!(out, "  #{pr}");
    }
    if !e.commit.is_empty() {
        let _ = write!(out, "  {}", e.commit);
    }
    if !e.outcome.is_empty() {
        let _ = write!(out, "  [{}]", e.outcome);
    }
    out.push('\n');
    if !e.files.is_empty() {
        let _ = writeln!(out, "      files:    {}", e.files.join(", "));
    }
    if !e.checks.is_empty() {
        let checks: Vec<String> = e
            .checks
            .iter()
            .map(|c| {
                let status = serde_json::to_value(c.status)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                format!("{}={status}", c.name)
            })
            .collect();
        let _ = writeln!(out, "      checks:   {}", checks.join(", "));
    }
    if !e.policies.is_empty() {
        let _ = writeln!(out, "      policies: {}", e.policies.join(", "));
    }
    if !e.approved_by.is_empty() {
        let _ = writeln!(out, "      approved: {}", e.approved_by.join(", "));
    }
    if !e.note.is_empty() {
        let _ = writeln!(out, "      note:     {}", e.note);
    }
}

/// The `seq` a file's first line claims. Only to be trusted once that line has
/// been verified.
fn first_seq(path: &std::path::Path) -> Option<u64> {
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(std::fs::File::open(path).ok()?),
        &mut line,
    )
    .ok()?;
    serde_json::from_str::<serde_json::Value>(&line)
        .ok()?
        .get("seq")?
        .as_u64()
}

/// `verify --log FILE --partial`.
fn verify_partial(log: &AuditLog, json: bool) -> std::result::Result<ExitCode, AuditError> {
    let report = log.verify_partial()?;
    let place = log.path().display().to_string();
    let (first, last) = report.range.unzip();
    if json {
        let v = serde_json::json!({
            "ok": true,
            "log": place,
            "records": report.records,
            "head": report.head,
            "anchor": null,
            "partial": true,
            "first": first,
            "last": last,
            "earlier_checked": false,
        });
        let v = crate::json_out::stamp("audit-verify", v);
        println!("{v:#}");
        return Ok(ExitCode::SUCCESS);
    }
    println!(
        "audit log part OK: {} record(s), head {} ({place})",
        report.records, report.head
    );
    match report.range {
        Some((first, last)) => {
            println!("first record #{first}, last record #{last}");
            if first > 0 {
                println!("not checked: anything before record #{first}");
            }
            println!("not anchored: a rewrite of the file, or records cut off its end, would go unnoticed");
        }
        None => println!("the file holds no record; nothing was checked"),
    }
    Ok(ExitCode::SUCCESS)
}

fn verify(args: VerifyArgs) -> Result<ExitCode> {
    let from_file = args.log.is_some();
    let log = Source::open(args.log, args.remote)?;
    let anchor_ref = log.anchor_ref();
    let verified = match &log {
        Source::File(file) if args.partial => match verify_partial(file, args.json) {
            Ok(code) => return Ok(code),
            Err(e) => Err(e),
        },
        _ => log.verify(),
    };
    match verified {
        Ok(report) => {
            let anchor = report
                .anchor
                .as_ref()
                .map(|a| serde_json::json!({ "ref": anchor_ref, "seq": a.seq, "hash": a.hash }));
            if args.json {
                let v = serde_json::json!({
                    "ok": true,
                    "log": log.place(),
                    "records": report.records,
                    "head": report.head,
                    "anchor": anchor,
                });
                let v = crate::json_out::stamp("audit-verify", v);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!(
                    "audit log OK: {} record(s), head {} ({})",
                    report.records,
                    report.head,
                    log.place()
                );
                match &report.anchor {
                    Some(a) => println!("anchored in {anchor_ref} at record #{}", a.seq),
                    None if report.records > 0 => println!(
                        "not anchored: no {ANCHOR_REF} (an older log, or --log); a full \
                         rewrite of the file would go unnoticed"
                    ),
                    None => {}
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(AuditError::Tampered { path, line, reason }) => {
            // Line N holds record seq N-1 in an intact log; in a part of one,
            // counted from its first record, unknown when that one is bad.
            let before = line.saturating_sub(1) as u64;
            let seq = match args.partial {
                false => Some(before),
                true if before == 0 => None,
                true => first_seq(&path).and_then(|first| first.checked_add(before)),
            };
            if args.json {
                let v = serde_json::json!({
                    "ok": false,
                    "log": path.display().to_string(),
                    "line": line,
                    "record": seq,
                    "reason": reason,
                });
                let v = crate::json_out::stamp("audit-verify", v);
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                let place = match seq {
                    Some(seq) => format!("record #{seq} (line {line})"),
                    None => format!("line {line}"),
                };
                println!(
                    "audit log TAMPERED: {place} of {}: {reason}",
                    path.display()
                );
                if reason.contains(ANCHOR_REF) {
                    println!(
                        "the log no longer holds the head anchored in {ANCHOR_REF}; none of it can be trusted."
                    );
                } else {
                    println!(
                        "records before it verify; this one and everything after it cannot be trusted."
                    );
                }
                if from_file
                    && !args.partial
                    && line == 1
                    && first_seq(&path).is_some_and(|s| s > 0)
                {
                    println!(
                        "if this file is an export that starts later, check it with --partial"
                    );
                }
            }
            Ok(ExitCode::from(1))
        }
        Err(e) => bail!(e),
    }
}

/// Parse a time for `--since`/`--until` into unix seconds.
fn parse_time(s: &str, now: u64) -> Result<u64> {
    let s = s.trim();
    if s.is_empty() {
        bail!("empty time");
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse().context("number too large");
    }
    // Relative age: 90m, 24h, 7d, 2w, 30s.
    if let Some(unit) = s.chars().last().filter(|c| c.is_ascii_alphabetic()) {
        let num = &s[..s.len() - 1];
        if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
            let n: u64 = num.parse().context("number too large")?;
            let mult = match unit {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                'd' => 86_400,
                'w' => 7 * 86_400,
                _ => bail!("unknown unit `{unit}` (use s, m, h, d or w)"),
            };
            return Ok(now.saturating_sub(n.saturating_mul(mult)));
        }
    }
    parse_utc(s).with_context(|| {
        "expected unix seconds, YYYY-MM-DD, YYYY-MM-DDTHH:MM:SSZ or an age like 7d"
    })
}

/// `YYYY-MM-DD`, optionally followed by `THH:MM[:SS]` and an optional `Z`. UTC.
fn parse_utc(s: &str) -> Result<u64> {
    let (date, time) = match s.split_once(['T', ' ']) {
        Some((d, t)) => (d, Some(t.strip_suffix('Z').unwrap_or(t))),
        None => (s, None),
    };
    let num = |t: &str| -> Result<i64> {
        if t.is_empty() || !t.bytes().all(|b| b.is_ascii_digit()) {
            bail!("not a number: `{t}`");
        }
        Ok(t.parse()?)
    };
    let parts: Vec<&str> = date.split('-').collect();
    let [y, m, d] = parts.as_slice() else {
        bail!("bad date `{date}`");
    };
    let (y, m, d) = (num(y)?, num(m)?, num(d)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        bail!("bad date `{date}`");
    }
    let mut secs = days_from_civil(y, m, d) * 86_400;
    if let Some(t) = time {
        let parts: Vec<&str> = t.split(':').collect();
        let (h, mi, se) = match parts.as_slice() {
            [h, mi] => (num(h)?, num(mi)?, 0),
            [h, mi, se] => (num(h)?, num(mi)?, num(se)?),
            _ => bail!("bad time `{t}`"),
        };
        if h > 23 || mi > 59 || se > 60 {
            bail!("bad time `{t}`");
        }
        secs += h * 3600 + mi * 60 + se;
    }
    u64::try_from(secs).context("time before 1970")
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
fn format_time(t: u64) -> String {
    let t = i64::try_from(t).unwrap_or(i64::MAX / 2);
    let (y, m, d) = civil_from_days(t.div_euclid(86_400));
    let s = t.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_parse() {
        let now = 10_000_000;
        let cases: [(&str, u64); 8] = [
            ("1700000000", 1_700_000_000),
            ("1970-01-01", 0),
            ("2026-12-01", 1_796_083_200),
            ("2026-12-01T09:30:00Z", 1_796_083_200 + 9 * 3600 + 30 * 60),
            ("2026-12-01T09:30", 1_796_083_200 + 9 * 3600 + 30 * 60),
            ("7d", now - 7 * 86_400),
            ("90m", now - 90 * 60),
            ("2w", now - 14 * 86_400),
        ];
        for (s, want) in cases {
            assert_eq!(parse_time(s, now).unwrap(), want, "{s}");
        }
        for bad in [
            "",
            "yesterday",
            "7y",
            "2026-13-01",
            "2026-12-01T25:00",
            "-5",
        ] {
            assert!(parse_time(bad, now).is_err(), "{bad}");
        }
    }

    #[test]
    fn format_round_trips() {
        for t in [
            0,
            1_796_083_200,
            951_782_400, /* 2000-02-29 */
            4_102_444_799,
        ] {
            let s = format_time(t);
            assert_eq!(parse_time(&s, 0).unwrap(), t, "{s}");
        }
        assert_eq!(format_time(1_796_083_200), "2026-12-01T00:00:00Z");
    }

    #[test]
    fn paths_match_files_and_directories() {
        let cases = [
            ("src/a.ts", "src/a.ts", true),
            ("src/a.ts", "src", true),
            ("src/a.ts", "src/", true),
            ("src/a.ts", "./src", true),
            ("src2/a.ts", "src", false),
            ("src/a.ts", "src/a", false),
            ("src/a.ts", "", true),
        ];
        for (file, p, want) in cases {
            assert_eq!(path_matches(file, p), want, "{file} vs {p}");
        }
    }
}
