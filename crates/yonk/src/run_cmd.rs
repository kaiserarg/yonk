//! `yonk run -- <test command>`: run a test command and print only what an
//! agent needs (bead yonk-5ns.18).
//!
//! Test runners print thousands of passing lines an agent pays for. This
//! runs the command with stdout and stderr captured in order (nothing is streamed),
//! then prints:
//!
//! 1. `exit <code>  <runner>  <passed> passed, <failed> failed, <skipped> skipped`
//!    plus `  (packages: <ok> ok, <failed> failed)` for plain `go test`, which
//!    names no passing test without `-v`;
//! 2. per failing test, `FAIL <name>` and its first error lines (`--lines`);
//! 3. the last `--tail` lines of the output whenever the command failed but
//!    no failing test could be named (a compile error, a crash, an unknown
//!    runner), so a failure is never hidden.
//!
//! Runners are recognized from their output, not the command line
//! ([`yonk_core::test_output`]): cargo test, pytest, go test, jest, vitest and
//! `node --test` (TAP). An unknown runner prints its last `--tail` lines.
//!
//! The exit code is the command's own (128 + the signal if it was killed),
//! so `yonk run -- cargo test && ...` behaves like `cargo test && ...`.
//! `--json` prints one `yonk/run` document (`schemas/run.schema.json`)
//! instead. The global `--budget`/`--cursor` page this output like any
//! command's (each page re-runs the command).

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::test_output::{self, Report};

use crate::agent_out;
use crate::json_out;

#[derive(Args, Debug)]
pub struct RunArgs {
    /// Print one `yonk/run` JSON document instead of text (see `schemas/run.schema.json`).
    #[arg(long)]
    pub json: bool,
    /// Error lines kept per failing test.
    #[arg(long, value_name = "N", default_value_t = 8)]
    pub lines: usize,
    /// Output lines kept when no failing test can be named (unknown runner, build error).
    #[arg(long, value_name = "N", default_value_t = 40)]
    pub tail: usize,
    /// The test command and its arguments, after `--` (e.g. `-- cargo test -p core`).
    #[arg(
        required = true,
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<String>,
}

pub fn run(args: RunArgs) -> Result<ExitCode> {
    let Some((program, rest)) = args.command.split_first() else {
        bail!("no command to run: `yonk run -- <test command>`");
    };
    let (status, output) = capture(program, rest)?;
    let code = exit_code(status);
    let text = agent_out::strip_ansi(&output);
    let lines: Vec<&str> = text.lines().collect();
    let report = test_output::recognize(&lines, args.lines);
    let summary = Summary::new(code, report, &lines, args.tail);
    if args.json {
        json_out::print(&json_out::stamp(
            "run",
            summary.json(&args.command, &lines, output.len()),
        ));
    } else {
        print!("{}", summary.text());
    }
    Ok(ExitCode::from(code))
}

/// Run the command, stdin closed, with stdout and stderr both writing to one
/// temporary file (one shared file offset), so the output keeps the order
/// the command wrote it in, as on a terminal. The file is removed after.
fn capture(program: &str, args: &[String]) -> Result<(ExitStatus, String)> {
    let path = log_path();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("creating {}", path.display()))?;
    let result = (|| {
        let err = file.try_clone().context("sharing the output file")?;
        let status = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                file.try_clone().context("sharing the output file")?,
            ))
            .stderr(Stdio::from(err))
            .status()
            .with_context(|| format!("running `{program}`"))?;
        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .with_context(|| format!("reading {}", path.display()))?;
        Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
    })();
    drop(file);
    let _ = std::fs::remove_file(&path);
    result
}

/// A fresh path in the temp directory for one run's output.
fn log_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    std::env::temp_dir().join(format!("yonk-run-{}-{nanos}.log", std::process::id()))
}

/// The command's exit code as one byte, never 0 for a failure: 128 + the
/// signal for a killed process (Unix), 1 for a code that does not fit.
pub(crate) fn exit_code(status: ExitStatus) -> u8 {
    if status.success() {
        return 0;
    }
    if let Some(c) = status.code() {
        return u8::try_from(c).ok().filter(|&c| c != 0).unwrap_or(1);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return u8::try_from(128 + sig).unwrap_or(1);
        }
    }
    1
}

/// What `yonk run` prints, in either form.
struct Summary<'a> {
    code: u8,
    report: Option<Report>,
    /// The tail kept when the failure would otherwise go unexplained.
    tail: &'a [&'a str],
    total_lines: usize,
}

impl<'a> Summary<'a> {
    fn new(code: u8, report: Option<Report>, lines: &'a [&'a str], tail: usize) -> Self {
        let named = report.as_ref().is_some_and(|r| !r.failures.is_empty());
        let failing = report
            .as_ref()
            .is_some_and(|r| r.failed > 0 || r.packages.is_some_and(|p| p.failed > 0));
        let unexplained = (code != 0 || failing) && !named;
        let keep = if report.is_none() || unexplained {
            tail
        } else {
            0
        };
        Summary {
            code,
            report,
            tail: &lines[lines.len().saturating_sub(keep)..],
            total_lines: lines.len(),
        }
    }

    fn runner(&self) -> &'static str {
        self.report.as_ref().map_or("unknown", |r| r.runner)
    }

    fn text(&self) -> String {
        let mut out = format!("exit {}  {}", self.code, self.runner());
        match &self.report {
            Some(r) => {
                out.push_str(&format!(
                    "  {} passed, {} failed, {} skipped",
                    r.passed, r.failed, r.skipped
                ));
                if let Some(p) = r.packages {
                    out.push_str(&format!("  (packages: {} ok, {} failed)", p.ok, p.failed));
                }
                out.push('\n');
            }
            None => out.push_str(&format!("  {} lines of output\n", self.total_lines)),
        }
        for f in self.report.iter().flat_map(|r| &r.failures) {
            out.push_str(&format!("FAIL {}\n", f.name));
            for l in &f.lines {
                out.push_str(&format!("  {l}\n"));
            }
        }
        if !self.tail.is_empty() {
            out.push_str(&format!(
                "--- last {} of {} lines\n",
                self.tail.len(),
                self.total_lines
            ));
            for l in self.tail {
                out.push_str(l.trim_end());
                out.push('\n');
            }
        }
        out
    }

    fn json(&self, command: &[String], lines: &[&str], bytes: usize) -> Value {
        let r = self.report.as_ref();
        let failures: Vec<Value> = r
            .iter()
            .flat_map(|r| &r.failures)
            .map(|f| json!({ "name": f.name, "lines": f.lines }))
            .collect();
        json!({
            "command": command,
            "runner": self.runner(),
            "exit_code": self.code,
            "passed": r.map(|r| r.passed),
            "failed": r.map(|r| r.failed),
            "skipped": r.map(|r| r.skipped),
            "packages": r
                .and_then(|r| r.packages)
                .map(|p| json!({ "ok": p.ok, "failed": p.failed })),
            "failures": failures,
            "tail": self.tail.iter().map(|l| l.trim_end()).collect::<Vec<_>>(),
            "output_lines": lines.len(),
            "output_bytes": bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_runner_keeps_the_tail_and_a_failure_without_names_too() {
        let lines: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let s = Summary::new(0, None, &lines, 40);
        assert_eq!(s.tail.len(), 40);
        assert_eq!(s.tail[0], "line 60");
        // Recognized, passing: no tail.
        let ok = Report {
            runner: "cargo",
            passed: 3,
            ..Report::default()
        };
        assert!(Summary::new(0, Some(ok), &lines, 40).tail.is_empty());
        // Recognized, but failing with no named test (a build error): tail.
        let build = Report {
            runner: "cargo",
            ..Report::default()
        };
        assert_eq!(Summary::new(101, Some(build), &lines, 40).tail.len(), 40);
    }

    #[test]
    fn go_packages_show_in_the_summary_line() {
        let lines = ["ok  \tm/a\t0.1s", "ok  \tm/b\t0.1s"];
        let report = || Report {
            runner: "go",
            packages: Some(test_output::Packages { ok: 2, failed: 0 }),
            ..Report::default()
        };
        let s = Summary::new(0, Some(report()), &lines, 40);
        assert_eq!(
            s.text(),
            "exit 0  go  0 passed, 0 failed, 0 skipped  (packages: 2 ok, 0 failed)\n"
        );
        let doc = s.json(&[], &lines, 0);
        assert_eq!(doc["packages"], json!({ "ok": 2, "failed": 0 }));
        // No per-package counts (other runners, `go test -v`): null.
        let plain = Report {
            runner: "cargo",
            ..Report::default()
        };
        let doc = Summary::new(0, Some(plain), &lines, 40).json(&[], &lines, 0);
        assert_eq!(doc["packages"], Value::Null);
        // A failed package with no failing test named (a build failure) keeps
        // the tail, even if the exit code were 0.
        let build = Report {
            packages: Some(test_output::Packages { ok: 1, failed: 1 }),
            ..report()
        };
        assert_eq!(Summary::new(0, Some(build), &lines, 40).tail.len(), 2);
    }

    #[test]
    fn exit_codes_never_turn_a_failure_into_zero() {
        let status = |code: i32| {
            Command::new("sh")
                .args(["-c", &format!("exit {code}")])
                .status()
                .unwrap()
        };
        assert_eq!(exit_code(status(0)), 0);
        assert_eq!(exit_code(status(3)), 3);
        assert_eq!(exit_code(status(101)), 101);
    }
}
