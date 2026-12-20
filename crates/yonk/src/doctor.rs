//! `yonk doctor`: explain why yonk is or isn't merging files in this repo.
//!
//! Runs a fixed list of checks, always in the same order, each reported as
//! `ok`, `warn` or `fail` with a one-line detail and, when not ok, a one-line
//! fix. Exit code 0 when nothing fails, 1 otherwise. Everything is read through
//! the `git` CLI and the filesystem; nothing is written and there is no network.
//!
//! Checks (stable `check` names, also the `--json` keys):
//! - `git-repo`: the current directory is inside a git work tree.
//! - `driver`: `merge.yonk.driver` is set and its program is a yonk binary
//!   that exists (on `PATH`, or at the path given). The detail names who
//!   installed it (`merge.yonk.installedBy`: `init` or `setup`) when recorded.
//!   On Unix a binary without an executable bit fails: git could not run it.
//! - `attributes`: `git check-attr merge` maps every MVP extension to `yonk`,
//!   which covers `.gitattributes`, `info/attributes` and the global file, and
//!   reports extensions that are missing or overridden by a later line. It
//!   also checks for stale yonk blocks in the root `.gitattributes`,
//!   `info/attributes` and the global attributes file (yonk-saz0, yonk-yb0d).
//!   An info block must repeat the repo's merge exclusions or it overrides them.
//! - `version`: this binary's version, and the driver binary's when it differs.
//!   The driver's `--version` gets [`VERSION_TIMEOUT`]; one that hangs is
//!   killed and reported as a warning (it would hang every merge too).
//! - `jj`: when a `.jj` directory exists, the `[merge-tools.yonk]` table is in
//!   jj's repo or user config, located like `yonk setup --jj` does (`jj config
//!   path --repo|--user`, else jj's documented defaults). Each `jj config
//!   path` call gets [`JJ_TIMEOUT`]; a hung jj is killed and doctor checks
//!   the default paths instead.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Args;

/// Extensions `yonk setup` maps to the driver (the MVP languages).
const MVP_EXTS: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go"];
const SETUP_FIX: &str = "run `yonk setup`";
/// How long the driver binary's `--version` may take before it is killed.
pub(crate) const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Args, Debug, Default)]
pub struct DoctorArgs {
    /// Print the `yonk/doctor` JSON document (a `checks` array of {check, status, detail, fix}) instead of text.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub check: &'static str,
    pub status: Status,
    pub detail: String,
    /// `None` when there is nothing to fix.
    pub fix: Option<String>,
}

impl Check {
    fn ok(check: &'static str, detail: impl Into<String>) -> Check {
        Check {
            check,
            status: Status::Ok,
            detail: detail.into(),
            fix: None,
        }
    }

    fn bad(
        check: &'static str,
        status: Status,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Check {
        Check {
            check,
            status,
            detail: detail.into(),
            fix: Some(fix.into()),
        }
    }
}

pub fn run(args: DoctorArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let checks = diagnose(&cwd);
    let mut out = std::io::stdout().lock();
    if args.json {
        writeln!(out, "{}", to_json(&checks))?;
    } else {
        write_text(&checks, &mut out)?;
    }
    let failed = checks.iter().any(|c| c.status == Status::Fail);
    Ok(if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

/// Runs every check from `cwd`. Never errors: a check that cannot run reports
/// itself as `warn` or `fail` instead.
pub fn diagnose(cwd: &Path) -> Vec<Check> {
    let git = Git { cwd };
    let top = git
        .run(&["rev-parse", "--show-toplevel"])
        .filter(|(code, out)| *code == 0 && !out.is_empty())
        .map(|(_, out)| PathBuf::from(out));

    let mut checks = Vec::with_capacity(5);
    checks.push(match &top {
        Some(t) => Check::ok("git-repo", format!("git work tree at {}", t.display())),
        None => Check::bad(
            "git-repo",
            Status::Fail,
            "not inside a git work tree",
            "cd into your repository (or run `git init`)",
        ),
    });

    let (driver_check, driver_bin) = check_driver(&git, top.as_deref());
    checks.push(driver_check);
    checks.push(check_attributes(top.as_deref()));
    checks.push(check_version(driver_bin.as_deref()));
    checks.push(check_jj(cwd));
    checks
}

struct Git<'a> {
    cwd: &'a Path,
}

impl Git<'_> {
    /// Runs git; `None` if git cannot be started. Returns (exit code, trimmed stdout).
    fn run(&self, args: &[&str]) -> Option<(i32, String)> {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.cwd)
            .output()
            .ok()?;
        Some((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        ))
    }
}

/// The `driver` check, plus the resolved driver binary when it exists.
fn check_driver(git: &Git, top: Option<&Path>) -> (Check, Option<PathBuf>) {
    const NAME: &str = "driver";
    let driver = match git.run(&["config", "--get", "merge.yonk.driver"]) {
        None => {
            return (
                Check::bad(
                    NAME,
                    Status::Fail,
                    "could not run git",
                    "install git and put it on PATH",
                ),
                None,
            )
        }
        Some((0, d)) if !d.is_empty() => d,
        Some(_) => {
            return (
                Check::bad(
                    NAME,
                    Status::Fail,
                    "merge.yonk.driver is not set",
                    SETUP_FIX,
                ),
                None,
            )
        }
    };
    let Some(program) = driver_program(&driver) else {
        return (
            Check::bad(
                NAME,
                Status::Fail,
                format!("merge.yonk.driver is empty or unparsable: {driver:?}"),
                SETUP_FIX,
            ),
            None,
        );
    };
    // git runs the driver from the top of the work tree.
    let base = top.map(Path::to_path_buf).unwrap_or_else(|| git.cwd.into());
    let Some(bin) = resolve_program(&program, &base, std::env::var_os("PATH")) else {
        return (
            Check::bad(
                NAME,
                Status::Fail,
                format!("merge.yonk.driver runs `{program}`, which does not exist"),
                "install yonk (`cargo install yonk` or `npm i -g yonk-cli`) or rerun `yonk setup`",
            ),
            None,
        );
    };
    if !is_executable(&bin) {
        return (
            Check::bad(
                NAME,
                Status::Fail,
                format!(
                    "merge.yonk.driver runs {}, which is not executable",
                    bin.display()
                ),
                format!(
                    "`chmod +x {}`, or reinstall yonk and rerun `yonk setup`",
                    bin.display()
                ),
            ),
            None,
        );
    }
    if !is_yonk_name(&bin) {
        return (
            Check::bad(
                NAME,
                Status::Warn,
                format!(
                    "merge.yonk.driver runs {}, which is not a yonk binary",
                    bin.display()
                ),
                SETUP_FIX,
            ),
            // Not yonk: don't run it for the version check.
            None,
        );
    }
    let mut detail = format!("merge.yonk.driver = {driver:?} ({})", bin.display());
    // `yonk init` and `yonk setup` record who installed the driver.
    if let Some((0, by)) = git.run(&["config", "--get", "merge.yonk.installedBy"]) {
        if !by.is_empty() {
            detail.push_str(&format!(", installed by `yonk {by}`"));
        }
    }
    (Check::ok(NAME, detail), Some(bin))
}

/// The program a driver command line runs: its first word, unquoted.
pub(crate) fn driver_program(driver: &str) -> Option<String> {
    let s = driver.trim_start();
    let first = s.chars().next()?;
    if first == '"' || first == '\'' {
        let rest = &s[1..];
        let end = rest.find(first)?;
        let p = &rest[..end];
        return (!p.is_empty()).then(|| p.to_owned());
    }
    s.split_whitespace().next().map(str::to_owned)
}

/// Finds `program` the way a shell would: as a path when it has a separator
/// (relative to `base`), else on `path`. On `PATH`, the first executable
/// match wins, like a shell; a non-executable match is returned only when
/// there is no executable one, so the caller can say why it cannot run.
fn resolve_program(program: &str, base: &Path, path: Option<OsString>) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 || program.contains('/') || program.contains('\\') {
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            base.join(p)
        };
        return full.is_file().then_some(full);
    }
    let path = path?;
    let mut not_executable = None;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let mut cands = vec![dir.join(program)];
        if cfg!(windows) {
            cands.push(dir.join(format!("{program}.exe")));
        }
        for cand in cands {
            if !cand.is_file() {
                continue;
            }
            if is_executable(&cand) {
                return Some(cand);
            }
            not_executable.get_or_insert(cand);
        }
    }
    not_executable
}

/// True when the file can be run: on Unix, some executable bit is set
/// (following symlinks); elsewhere every existing file counts.
fn is_executable(bin: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(bin).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        bin.is_file()
    }
}

/// True when the file's name says it is yonk (`yonk`, `yonk.exe`, `yonk-cli`...).
fn is_yonk_name(bin: &Path) -> bool {
    bin.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("yonk"))
}

/// How one extension is mapped, from a `git check-attr merge` value.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mapping {
    Yonk,
    Missing,
    /// Mapped to something else by a later line (the value git ends up with).
    Overridden(String),
}

pub(crate) fn classify(value: &str) -> Mapping {
    match value {
        "yonk" => Mapping::Yonk,
        "unspecified" | "" => Mapping::Missing,
        other => Mapping::Overridden(other.to_owned()),
    }
}

/// Parses `git check-attr merge -- a b c` output: `<path>: merge: <value>` per line.
fn parse_check_attr(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (path, value) = l.rsplit_once(": merge: ")?;
            Some((path.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

fn check_attributes(top: Option<&Path>) -> Check {
    const NAME: &str = "attributes";
    let Some(top) = top else {
        return Check::bad(
            NAME,
            Status::Fail,
            "not checked: not inside a git work tree",
            "cd into your repository, then run `yonk doctor` again",
        );
    };
    let git = Git { cwd: top };
    // Probe a file per extension at the top of the work tree; check-attr
    // applies the global file, .gitattributes and info/attributes in order.
    let probes: Vec<String> = MVP_EXTS
        .iter()
        .map(|e| format!("yonk-doctor-probe.{e}"))
        .collect();
    let mut args = vec!["check-attr", "merge", "--"];
    args.extend(probes.iter().map(String::as_str));
    let values = match git.run(&args) {
        Some((0, out)) => parse_check_attr(&out),
        _ => {
            return Check::bad(
                NAME,
                Status::Warn,
                "could not run `git check-attr`",
                "check that git works in this repository",
            )
        }
    };
    let mut missing = Vec::new();
    let mut overridden = Vec::new();
    for ext in MVP_EXTS {
        let probe = format!("yonk-doctor-probe.{ext}");
        let value = values
            .iter()
            .find(|(p, _)| p.ends_with(&probe))
            .map(|(_, v)| v.as_str())
            .unwrap_or("unspecified");
        match classify(value) {
            Mapping::Yonk => {}
            Mapping::Missing => missing.push(format!("*.{ext}")),
            Mapping::Overridden(v) => overridden.push(format!("*.{ext} (merge={v})")),
        }
    }
    let mut stale = Vec::new();
    let mut fixes = Vec::new();
    let root = top.join(".gitattributes");
    let inherited = std::fs::read_to_string(&root).unwrap_or_default();
    if let Some(detail) = stale_block(".gitattributes", "", &inherited) {
        stale.push(detail);
        fixes.push("rerun `yonk setup`".to_owned());
    }
    let mut checked = vec![root];
    if let Some((0, label)) = git.run(&["rev-parse", "--git-path", "info/attributes"]) {
        let path = top.join(&label);
        if let Some(detail) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| stale_block(&label, &inherited, &text))
        {
            stale.push(detail);
            fixes.push(format!("update or remove the yonk block in {label} (`yonk setup` writes .gitattributes, not this file)"));
        }
        checked.push(path);
    }
    if let Some(label) = global_attributes_path(&git) {
        let path = top.join(&label);
        let canonical = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        let global = canonical(&path);
        if !checked.iter().any(|p| canonical(p) == global) {
            if let Some(detail) = std::fs::read_to_string(path)
                .ok()
                .and_then(|text| stale_block(&label.to_string_lossy(), "", &text))
            {
                stale.push(detail);
                fixes.push("rerun `yonk setup --global`".to_owned());
            }
        }
    }
    if missing.is_empty() && overridden.is_empty() {
        if !stale.is_empty() {
            return Check::bad(NAME, Status::Warn, stale.join("; "), fixes.join("; "));
        }
        return Check::ok(
            NAME,
            format!("all MVP extensions use the yonk driver: {}", ext_list()),
        );
    }
    let mut parts = Vec::new();
    if !missing.is_empty() {
        parts.push(format!("not mapped to yonk: {}", missing.join(", ")));
    }
    if !overridden.is_empty() {
        parts.push(format!(
            "overridden by a later attributes line: {}",
            overridden.join(", ")
        ));
    }
    parts.extend(stale);
    let none_mapped = missing.len() + overridden.len() == MVP_EXTS.len();
    if none_mapped {
        Check::bad(NAME, Status::Fail, parts.join("; "), SETUP_FIX)
    } else {
        let fix = if overridden.is_empty() {
            SETUP_FIX.to_owned()
        } else {
            "remove or reorder the overriding lines (see `git check-attr merge -- <file>`), or rerun `yonk setup`".to_owned()
        };
        Check::bad(NAME, Status::Warn, parts.join("; "), fix)
    }
}

/// How many lines of each kind a stale-block detail names before `and N more`.
const STALE_LIST_MAX: usize = 5;

fn global_attributes_path(git: &Git<'_>) -> Option<PathBuf> {
    if let Some((0, path)) = git.run(&["config", "--path", "--get", "core.attributesFile"]) {
        if !path.is_empty() {
            return Some(path.into());
        }
    }
    let dir = |key: &str| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let config = dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|home| home.join(".config")))?;
    Some(config.join("git/attributes"))
}

/// Compare a complete block with setup's output for all preceding rules.
pub(crate) fn stale_block(file: &str, inherited: &str, text: &str) -> Option<String> {
    let (before, after) = crate::setup::split_block(text)?;
    let mut ctx = inherited.to_owned();
    if !ctx.is_empty() && !ctx.ends_with('\n') {
        ctx.push('\n');
    }
    ctx.push_str(before);
    let expected = crate::setup::block(&ctx);
    let installed = &text[before.len()..text.len() - after.len()];
    if installed == expected {
        return None;
    }
    let lines = |block: &str| -> Vec<String> {
        block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect()
    };
    let (installed, expected) = (lines(installed), lines(&expected));
    let kept = crate::bench::attrs::MergeAttrs::parse(&ctx).kept_lines();
    let kept: Vec<&str> = kept.lines().collect();
    let (mut unrepeated, mut lacking) = (Vec::new(), Vec::new());
    for line in expected.iter().filter(|l| !installed.contains(l)) {
        if kept.contains(&line.as_str()) {
            unrepeated.push(line.as_str());
        } else {
            lacking.push(line.as_str());
        }
    }
    let extra: Vec<&str> = installed
        .iter()
        .filter(|l| !expected.contains(l))
        .map(String::as_str)
        .collect();
    let mut parts = Vec::new();
    if !unrepeated.is_empty() {
        parts.push(format!(
            "it does not repeat this repo's own merge settings, so Yonk merges those files instead: {}",
            short_list(&unrepeated)
        ));
    }
    if !lacking.is_empty() {
        parts.push(format!("it lacks: {}", short_list(&lacking)));
    }
    if !extra.is_empty() {
        parts.push(format!(
            "it still has lines `yonk setup` no longer writes: {}",
            short_list(&extra)
        ));
    }
    if parts.is_empty() {
        // Same lines, different order or spacing: still not what setup writes.
        parts.push("its lines differ in order or layout".to_owned());
    }
    Some(format!(
        "the yonk block in {file} is stale against the lines above it ({})",
        parts.join("; ")
    ))
}

/// `a, b, c` for at most [`STALE_LIST_MAX`] items, then `and N more`.
fn short_list(items: &[&str]) -> String {
    let shown = items.len().min(STALE_LIST_MAX);
    let mut s = items[..shown].join(", ");
    if items.len() > shown {
        s.push_str(&format!(" and {} more", items.len() - shown));
    }
    s
}

fn ext_list() -> String {
    MVP_EXTS.join(", ")
}

fn check_version(driver_bin: Option<&Path>) -> Check {
    const NAME: &str = "version";
    let mine = env!("CARGO_PKG_VERSION");
    let Some(bin) = driver_bin else {
        return Check::ok(NAME, format!("yonk {mine} (this binary)"));
    };
    let theirs = match probe_version(bin, VERSION_TIMEOUT) {
        Probe::TimedOut => {
            return Check::bad(
                NAME,
                Status::Warn,
                format!(
                    "yonk {mine} (this binary); `{} --version` did not finish within {}s and was killed, so merges through it may hang too",
                    bin.display(),
                    VERSION_TIMEOUT.as_secs()
                ),
                "reinstall yonk, then rerun `yonk setup`",
            )
        }
        Probe::Done(v) => v,
    };
    match theirs {
        Some(v) if v == mine => Check::ok(NAME, format!("yonk {mine} ({})", bin.display())),
        Some(v) => Check::bad(
            NAME,
            Status::Warn,
            format!(
                "this binary is yonk {mine} but the merge driver runs yonk {v} ({})",
                bin.display()
            ),
            "update the yonk on PATH, or rerun `yonk setup` with the one you want",
        ),
        None => Check::bad(
            NAME,
            Status::Warn,
            format!(
                "yonk {mine} (this binary); `{} --version` gave no version",
                bin.display()
            ),
            "reinstall yonk, then rerun `yonk setup`",
        ),
    }
}

/// What running the driver's `--version` gave.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Probe {
    /// It exited in time: its version, if it succeeded and printed one.
    Done(Option<String>),
    /// It was still running (or holding its output open) at the timeout.
    TimedOut,
}

/// Runs `bin --version` under [`run_bounded`].
pub(crate) fn probe_version(bin: &Path, timeout: Duration) -> Probe {
    let mut cmd = Command::new(bin);
    cmd.arg("--version");
    match run_bounded(&mut cmd, timeout) {
        Bounded::Failed | Bounded::Exited { success: false, .. } => Probe::Done(None),
        Bounded::TimedOut => Probe::TimedOut,
        Bounded::Exited { stdout, .. } => {
            Probe::Done(parse_version(&String::from_utf8_lossy(&stdout)))
        }
    }
}

/// How long doctor waits for each `jj config path` call.
pub(crate) const JJ_TIMEOUT: Duration = Duration::from_secs(5);

/// What running a bounded command gave.
#[derive(Debug)]
pub(crate) enum Bounded {
    /// It exited in time, with the first 64 KiB of its stdout.
    Exited { success: bool, stdout: Vec<u8> },
    /// It could not be spawned or waited on.
    Failed,
    /// It was still running (or holding its output open) at the timeout.
    TimedOut,
}

/// Runs `cmd` with no stdin, piped stdout and no stderr, killing it (and, on
/// Unix, its process group) once `timeout` passes. stdout is read on a helper
/// thread so a chatty binary cannot block on a full pipe; a grandchild that
/// keeps the pipe open only leaves that thread behind, never `yonk doctor`
/// waiting.
pub(crate) fn run_bounded(cmd: &mut Command, timeout: Duration) -> Bounded {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let start = Instant::now();
    let Some(mut child) = spawn_retrying_busy(cmd, start, timeout) else {
        return Bounded::Failed;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            // Cap what we keep: callers want a few short lines.
            let _ = (&mut stdout).take(64 * 1024).read_to_end(&mut buf);
            let _ = tx.send(buf);
        });
    }
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                kill_group(&mut child);
                return Bounded::Failed;
            }
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            kill_group(&mut child);
            return Bounded::TimedOut;
        }
        std::thread::sleep(pause.min(timeout - elapsed));
        pause = (pause * 2).min(Duration::from_millis(50));
    };
    let left = timeout.saturating_sub(start.elapsed());
    let stdout = match rx.recv_timeout(left) {
        Ok(out) => out,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // The binary exited but something it started still holds stdout.
            kill_group(&mut child);
            return Bounded::TimedOut;
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Vec::new(),
    };
    Bounded::Exited {
        success: status.success(),
        stdout,
    }
}

/// Spawns `cmd`, retrying while exec fails with ETXTBSY ("Text file busy")
/// until `timeout` (counted from `start`) runs out.
///
/// ETXTBSY is transient: some process still holds the binary open for
/// writing, typically an install that is replacing it, or a child that
/// another thread forked while it had the file open and that has not reached
/// its own exec yet. Any other spawn error is final.
fn spawn_retrying_busy(
    cmd: &mut Command,
    start: Instant,
    timeout: Duration,
) -> Option<std::process::Child> {
    let mut pause = Duration::from_millis(1);
    loop {
        match cmd.spawn() {
            Ok(child) => return Some(child),
            Err(e) if is_text_file_busy(&e) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    return None;
                }
                std::thread::sleep(pause.min(timeout - elapsed));
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

/// ETXTBSY is 26 on Linux, macOS and the BSDs.
fn is_text_file_busy(e: &std::io::Error) -> bool {
    cfg!(unix) && e.raw_os_error() == Some(26)
}

/// Kills `child` and, on Unix, the rest of its process group, then reaps it.
fn kill_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-s", "KILL", "--"])
            .arg(format!("-{}", child.id()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// `yonk 0.1.2` -> `0.1.2`.
pub(crate) fn parse_version(out: &str) -> Option<String> {
    let mut words = out.split_whitespace();
    if words.next()? != "yonk" {
        return None;
    }
    words.next().map(str::to_owned)
}

fn check_jj(cwd: &Path) -> Check {
    check_jj_with(
        &crate::jj::JjEnv {
            cwd: cwd.to_path_buf(),
            vars: Vec::new(),
            jj: Some("jj".into()),
        },
        JJ_TIMEOUT,
    )
}

/// The `jj` check against `env`. The config files are resolved like
/// `yonk setup --jj` resolves them (`jj config path`, else jj's defaults), so
/// doctor looks exactly where setup writes.
///
/// Each `jj config path` call is bounded by `timeout`; when jj hangs, doctor
/// falls back to jj's default paths and says so if none has the table.
fn check_jj_with(env: &crate::jj::JjEnv, timeout: Duration) -> Check {
    const NAME: &str = "jj";
    const FIX: &str = "run `yonk setup --jj`";
    let Some(dot_jj) = env
        .cwd
        .ancestors()
        .map(|d| d.join(".jj"))
        .find(|d| d.is_dir())
    else {
        return Check::ok(NAME, "no .jj directory; jj check skipped");
    };
    let found = crate::jj::config_files(env, timeout);
    for f in found.files {
        if std::fs::read_to_string(&f).is_ok_and(|t| has_jj_table(&t)) {
            return Check::ok(
                NAME,
                format!("[merge-tools.yonk] configured in {}", f.display()),
            );
        }
    }
    let missing = format!(
        "{} exists but no jj config has [merge-tools.yonk]",
        dot_jj.display()
    );
    let detail = if found.jj_timed_out {
        format!(
            "`jj config path` did not finish within {}s and was killed; checked jj's default config paths: {missing}",
            timeout.as_secs_f64().ceil()
        )
    } else {
        missing
    };
    Check::bad(NAME, Status::Warn, detail, FIX)
}

/// True when a jj TOML config defines the `yonk` merge tool, by the same
/// rules `yonk setup --jj` uses (header, sub-table, dotted key).
pub(crate) fn has_jj_table(text: &str) -> bool {
    crate::jj::defines_yonk_tool(text)
}

fn write_text(checks: &[Check], out: &mut dyn Write) -> Result<()> {
    for c in checks {
        writeln!(
            out,
            "{:<4}  {:<10}  {}",
            c.status.as_str(),
            c.check,
            c.detail
        )?;
        if let Some(fix) = &c.fix {
            writeln!(out, "{:<4}  {:<10}  fix: {fix}", "", "")?;
        }
    }
    let fails = checks.iter().filter(|c| c.status == Status::Fail).count();
    let warns = checks.iter().filter(|c| c.status == Status::Warn).count();
    writeln!(out, "\n{fails} failed, {warns} warnings")?;
    Ok(())
}

/// The stable `--json` form: the `yonk/doctor` envelope with `checks`, an
/// array of `{check, status, detail, fix}` in check order; `fix` is `null`
/// when the check is ok.
pub fn to_json(checks: &[Check]) -> String {
    let arr: Vec<serde_json::Value> = checks
        .iter()
        .map(|c| {
            serde_json::json!({
                "check": c.check,
                "status": c.status.as_str(),
                "detail": c.detail,
                "fix": c.fix,
            })
        })
        .collect();
    let doc = serde_json::json!({ "checks": arr });
    crate::json_out::stamp("doctor", doc).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_program_table() {
        let cases: &[(&str, Option<&str>)] = &[
            ("yonk merge --marker-size %L %O %A %B %P", Some("yonk")),
            ("  /opt/bin/yonk merge %O %A %B", Some("/opt/bin/yonk")),
            ("\"/a b/yonk\" merge %O", Some("/a b/yonk")),
            ("'./bin/yonk' merge", Some("./bin/yonk")),
            ("\"unterminated merge", None),
            ("\"\" merge", None),
            ("", None),
            ("   ", None),
        ];
        for (input, want) in cases {
            assert_eq!(driver_program(input).as_deref(), *want, "for {input:?}");
        }
    }

    #[test]
    fn stale_block_table() {
        use crate::setup::{install_block, BLOCK_END, BLOCK_START};
        // A block written by a yonk before yonk-9m6a: Yonk's routing lines only.
        let old_block = install_block("");
        let current = install_block("package-lock.json -merge\n*.png binary\n");
        let info = ".git/info/attributes";
        let rule = "package-lock.json -merge\n";
        let detail = stale_block(info, rule, &old_block).unwrap();
        for needle in [info, "does not repeat", rule.trim()] {
            assert!(detail.contains(needle), "{detail}");
        }
        for inherited in [rule, &current] {
            assert_eq!(
                stale_block(info, inherited, &crate::setup::block(inherited)),
                None
            );
        }
        assert_eq!(
            stale_block(
                info,
                rule.trim(),
                &format!(
                    "*.png binary\n{}",
                    crate::setup::block("package-lock.json -merge\n*.png binary\n")
                )
            ),
            None
        );
        // (name, attributes file, Some(needles in the detail) or None for fresh)
        let cases: Vec<(&str, String, Option<&[&str]>)> = vec![
            ("no file content", String::new(), None),
            ("no block", "*.ts merge=text\n".to_owned(), None),
            ("fresh block", install_block("*.ts merge=text\n"), None),
            ("fresh block with kept lines", current.clone(), None),
            (
                "lines after the block do not matter",
                format!("{current}CHANGES.md merge=union\n"),
                None,
            ),
            (
                "pre-9m6a block under a -merge line",
                format!("package-lock.json -merge\n{old_block}"),
                Some(&["does not repeat", "package-lock.json -merge"]),
            ),
            (
                "merge=binary and the binary macro",
                format!("yarn.lock merge=binary\n*.lock binary\n{old_block}"),
                Some(&["yarn.lock merge=binary", "*.lock -merge"]),
            ),
            (
                "the repo dropped its -merge line",
                current.replacen("package-lock.json -merge\n", "", 1),
                Some(&["still has", "package-lock.json -merge"]),
            ),
            (
                "a routing line is missing",
                old_block.replacen("*.py merge=yonk\n", "", 1),
                Some(&["lacks", "*.py merge=yonk"]),
            ),
            (
                "an unknown line inside the block",
                old_block.replacen(BLOCK_END, &format!("*.zz merge=yonk\n{BLOCK_END}"), 1),
                Some(&["still has", "*.zz merge=yonk"]),
            ),
            (
                "same lines, other order",
                {
                    let body: Vec<&str> = old_block
                        .lines()
                        .filter(|l| *l != BLOCK_START && *l != BLOCK_END)
                        .rev()
                        .collect();
                    format!("{BLOCK_START}\n{}\n{BLOCK_END}\n", body.join("\n"))
                },
                Some(&["order or layout"]),
            ),
        ];
        for (name, text, want) in cases {
            let got = stale_block(".gitattributes", "", &text);
            match (want, got) {
                (None, None) => {}
                (Some(needles), Some(detail)) => {
                    assert!(detail.contains(".gitattributes"), "{name}: {detail}");
                    for n in needles {
                        assert!(detail.contains(n), "{name}: {detail:?} lacks {n:?}");
                    }
                }
                (want, got) => panic!("{name}: want {want:?}, got {got:?}"),
            }
        }
    }

    #[test]
    fn short_list_caps_at_max() {
        assert_eq!(short_list(&["a", "b"]), "a, b");
        let many = ["1", "2", "3", "4", "5", "6", "7"];
        assert_eq!(short_list(&many), "1, 2, 3, 4, 5 and 2 more");
    }

    #[test]
    fn classify_table() {
        assert_eq!(classify("yonk"), Mapping::Yonk);
        assert_eq!(classify("unspecified"), Mapping::Missing);
        assert_eq!(classify("unset"), Mapping::Overridden("unset".into()));
        assert_eq!(classify("text"), Mapping::Overridden("text".into()));
    }

    #[test]
    fn check_attr_parsing() {
        let out = "a.ts: merge: yonk\nsub dir/b.py: merge: unspecified\nnoise\n";
        assert_eq!(
            parse_check_attr(out),
            vec![
                ("a.ts".to_owned(), "yonk".to_owned()),
                ("sub dir/b.py".to_owned(), "unspecified".to_owned()),
            ]
        );
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("yonk 0.0.1\n").as_deref(), Some("0.0.1"));
        assert_eq!(parse_version("git version 2.4"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn jj_table_detection() {
        assert!(has_jj_table("[merge-tools.yonk]\nprogram = \"yonk\"\n"));
        assert!(has_jj_table("x = 1\n  [ merge-tools.\"yonk\" ]  # c\n"));
        assert!(!has_jj_table("[merge-tools.other]\n"));
        assert!(!has_jj_table("# [merge-tools.yonkx]\n"));
        assert!(!has_jj_table("[merge-tools.yonkx]\n"));
        assert!(has_jj_table("merge-tools.yonk.program = \"yonk\"\n"));
        assert!(has_jj_table(
            "[merge-tools]\nyonk = { program = \"yonk\" }\n"
        ));
    }

    #[test]
    fn yonk_names() {
        assert!(is_yonk_name(Path::new("/usr/bin/yonk")));
        assert!(is_yonk_name(Path::new("C:/bin/yonk.exe")));
        assert!(!is_yonk_name(Path::new("/usr/bin/cat")));
    }

    /// A temp dir with shell scripts in it, removed on drop.
    #[cfg(unix)]
    struct Scripts(PathBuf);

    #[cfg(unix)]
    impl Scripts {
        fn new(tag: &str) -> Scripts {
            let dir =
                std::env::temp_dir().join(format!("yonk-doctor-unit-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scripts(dir)
        }

        /// Writes the script `name` with `mode`.
        ///
        /// The file that gets run is written by `cp`, never by this process:
        /// a writable fd on it here would leak into any child that another
        /// test thread forks meanwhile (until that child's exec), and running
        /// the script then fails with ETXTBSY ("Text file busy"), which
        /// `probe_version` reports as `Done(None)`. Same fix as `copy_exe`
        /// in tests/listings.rs.
        fn write(&self, name: &str, body: &str, mode: u32) -> PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let p = self.0.join(name);
            let staged = self.0.join(format!("{name}.staged"));
            std::fs::write(&staged, format!("#!/bin/sh\n{body}\n")).unwrap();
            let out = Command::new("cp")
                .arg(&staged)
                .arg(&p)
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "cp {}: {}",
                p.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            std::fs::remove_file(&staged).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p
        }
    }

    #[cfg(unix)]
    impl Drop for Scripts {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The `jj` check's sandbox: a `repo/.jj/repo` dir, a fake HOME, and the
    /// env vars pointing at it. `jj` is the fake jj program (or none).
    #[cfg(unix)]
    fn jj_env(s: &Scripts, jj: Option<&Path>) -> crate::jj::JjEnv {
        let home = s.0.join("home");
        std::fs::create_dir_all(s.0.join("repo/.jj/repo")).unwrap();
        std::fs::create_dir_all(s.0.join("repo/src")).unwrap();
        std::fs::create_dir_all(home.join(".config/jj")).unwrap();
        crate::jj::JjEnv {
            cwd: s.0.join("repo/src"),
            vars: vec![
                ("HOME".into(), home.clone().into()),
                ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
                ("JJ_CONFIG".into(), OsString::new()),
            ],
            jj: jj.map(|p| p.as_os_str().to_owned()),
        }
    }

    /// A fake `jj` printing `user` for `config path --user` and `repo` for
    /// `--repo`; an empty answer makes that scope exit 1, as jj does outside
    /// a repo.
    #[cfg(unix)]
    fn fake_jj(s: &Scripts, user: &[&Path], repo: Option<&Path>) -> PathBuf {
        let lines = |ps: &[&Path]| -> String {
            ps.iter()
                .map(|p| format!("echo '{}'", p.display()))
                .collect::<Vec<_>>()
                .join("; ")
        };
        let user = if user.is_empty() {
            "exit 1".to_owned()
        } else {
            lines(user)
        };
        let repo = repo.map_or("exit 1".to_owned(), |r| lines(&[r]));
        let body = format!(
            "[ \"$1 $2\" = 'config path' ] || exit 2\ncase \"$3\" in\n--user) {user};;\n--repo) {repo};;\n*) exit 2;;\nesac"
        );
        s.write("jj", &body, 0o755)
    }

    #[cfg(unix)]
    #[test]
    fn jj_check_reads_the_files_jj_config_path_names() {
        const TABLE: &str = "[merge-tools.yonk]\nprogram = \"yonk\"\n";
        #[derive(Clone, Copy)]
        enum Jj {
            None,
            Fails,
            User(&'static [&'static str]),
            Repo(&'static str),
        }
        // (name, jj's answer, files under the sandbox with the table, files
        // without it, want detail fragment: `Some(file)` ok naming it, `None` warn)
        type Case = (
            &'static str,
            Jj,
            &'static [&'static str],
            &'static [&'static str],
            Option<&'static str>,
        );
        let cases: &[Case] = &[
            (
                "no jj: XDG default",
                Jj::None,
                &["home/.config/jj/config.toml"],
                &[],
                Some("home/.config/jj/config.toml"),
            ),
            (
                "no jj: ~/.jjconfig.toml",
                Jj::None,
                &["home/.jjconfig.toml"],
                &[],
                Some("home/.jjconfig.toml"),
            ),
            (
                "no jj: repo default",
                Jj::None,
                &["repo/.jj/repo/config.toml"],
                &[],
                Some("repo/.jj/repo/config.toml"),
            ),
            (
                "no jj: nothing",
                Jj::None,
                &[],
                &["home/.config/jj/config.toml"],
                None,
            ),
            (
                "jj fails: defaults",
                Jj::Fails,
                &["home/.config/jj/config.toml"],
                &[],
                Some("home/.config/jj/config.toml"),
            ),
            (
                "jj user path",
                Jj::User(&["elsewhere/jj.toml"]),
                &["elsewhere/jj.toml"],
                &[],
                Some("elsewhere/jj.toml"),
            ),
            // jj's answer wins: a table in a file jj does not read is no fix.
            (
                "jj user path, table only in default",
                Jj::User(&["elsewhere/jj.toml"]),
                &["home/.config/jj/config.toml"],
                &["elsewhere/jj.toml"],
                None,
            ),
            (
                "jj lists two user files",
                Jj::User(&["a.toml", "b.toml"]),
                &["a.toml"],
                &["b.toml"],
                Some("a.toml"),
            ),
            (
                "jj user dir: its toml files",
                Jj::User(&["conf.d"]),
                &["conf.d/yonk.toml"],
                &["conf.d/other.toml"],
                Some("conf.d/yonk.toml"),
            ),
            (
                "jj repo path",
                Jj::Repo("store/config.toml"),
                &["store/config.toml"],
                &[],
                Some("store/config.toml"),
            ),
            (
                "jj repo path, table only in default",
                Jj::Repo("store/config.toml"),
                &["repo/.jj/repo/config.toml"],
                &[],
                None,
            ),
        ];
        for (i, (name, jj, with, without, want)) in cases.iter().enumerate() {
            let s = Scripts::new(&format!("jj-{i}"));
            let abs = |r: &str| s.0.join(r);
            let bin = match jj {
                Jj::None => None,
                Jj::Fails => Some(fake_jj(&s, &[], None)),
                Jj::User(us) => {
                    let us: Vec<PathBuf> = us.iter().map(|u| abs(u)).collect();
                    let refs: Vec<&Path> = us.iter().map(PathBuf::as_path).collect();
                    Some(fake_jj(&s, &refs, None))
                }
                Jj::Repo(r) => Some(fake_jj(&s, &[], Some(&abs(r)))),
            };
            let env = jj_env(&s, bin.as_deref());
            for (files, text) in [(*with, TABLE), (*without, "[ui]\n")] {
                for f in files {
                    let f = abs(f);
                    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                    std::fs::write(&f, text).unwrap();
                }
            }
            let c = check_jj_with(&env, Duration::from_secs(20));
            match want {
                Some(file) => {
                    assert_eq!(c.status, Status::Ok, "{name}: {}", c.detail);
                    let want = format!("configured in {}", abs(file).display());
                    assert!(c.detail.ends_with(&want), "{name}: {}", c.detail);
                }
                None => {
                    assert_eq!(c.status, Status::Warn, "{name}: {}", c.detail);
                    assert_eq!(c.fix.as_deref(), Some("run `yonk setup --jj`"), "{name}");
                }
            }
        }
    }

    /// A hung `jj config path` is killed at the timeout and doctor falls back
    /// to jj's default paths; a timeout alone never gives Ok.
    #[cfg(unix)]
    #[test]
    fn jj_check_times_out_a_hung_jj() {
        const TABLE: &str = "[merge-tools.yonk]\nprogram = \"yonk\"\n";
        let timeout = Duration::from_millis(500);
        // (name, jj body, `$S` is the sandbox; table in the XDG default?, want ok)
        let cases: [(&str, &str, bool, bool); 4] = [
            ("a: hang, table in default", "sleep 30", true, true),
            ("b: hang, no table", "sleep 30", false, false),
            (
                "c: grandchild holds the pipe",
                "sleep 30 &\necho \"$S/x.toml\"",
                false,
                false,
            ),
            (
                "d: repo answers, user hangs",
                "case \"$3\" in --repo) echo \"$S/plain.toml\";; *) sleep 30;; esac",
                true,
                true,
            ),
        ];
        for (i, (name, body, table, ok)) in cases.iter().enumerate() {
            let s = Scripts::new(&format!("jj-hang-{i}"));
            let body = body.replace("$S", &s.0.display().to_string());
            let bin = s.write("jj", &body, 0o755);
            let env = jj_env(&s, Some(&bin));
            std::fs::write(s.0.join("plain.toml"), "[ui]\n").unwrap();
            let f = s.0.join("home/.config/jj/config.toml");
            std::fs::write(&f, if *table { TABLE } else { "[ui]\n" }).unwrap();
            let start = Instant::now();
            let c = check_jj_with(&env, timeout);
            assert!(
                start.elapsed() < timeout + Duration::from_secs(5),
                "{name}: took {:?}",
                start.elapsed()
            );
            if *ok {
                assert_eq!(c.status, Status::Ok, "{name}: {}", c.detail);
                assert!(c.detail.ends_with(&f.display().to_string()), "{name}");
            } else {
                assert_eq!(c.status, Status::Warn, "{name}: {}", c.detail);
                assert!(c.detail.contains("did not finish"), "{name}: {}", c.detail);
                assert_eq!(c.fix.as_deref(), Some("run `yonk setup --jj`"), "{name}");
            }
        }
    }

    /// After `--repo` times out, jj is not asked about `--user`.
    #[cfg(unix)]
    #[test]
    fn jj_check_skips_user_scope_after_a_repo_timeout() {
        let s = Scripts::new("jj-hang-log");
        let log = s.0.join("calls.log");
        let body = format!("echo \"$3\" >> '{}'\nsleep 30", log.display());
        let bin = s.write("jj", &body, 0o755);
        let env = jj_env(&s, Some(&bin));
        let c = check_jj_with(&env, Duration::from_millis(500));
        assert_eq!(c.status, Status::Warn, "{}", c.detail);
        assert_eq!(std::fs::read_to_string(&log).unwrap().trim(), "--repo");
    }

    #[cfg(unix)]
    #[test]
    fn jj_check_skips_without_a_jj_dir() {
        let s = Scripts::new("jj-none");
        let env = crate::jj::JjEnv {
            cwd: s.0.clone(),
            vars: Vec::new(),
            jj: None,
        };
        let c = check_jj_with(&env, Duration::from_secs(20));
        assert_eq!(c.status, Status::Ok);
        assert!(c.detail.contains("skipped"), "{}", c.detail);
    }

    /// Whatever file `yonk setup --jj` writes, doctor finds, for both scopes.
    #[cfg(unix)]
    #[test]
    fn jj_check_finds_what_setup_jj_wrote() {
        for global in [false, true] {
            let s = Scripts::new(&format!("jj-setup-{global}"));
            let user = s.0.join("custom/user.toml");
            let repo = s.0.join("custom/repo.toml");
            let bin = fake_jj(&s, &[&user], Some(&repo));
            let env = jj_env(&s, Some(&bin));
            assert_eq!(
                check_jj_with(&env, Duration::from_secs(20)).status,
                Status::Warn,
                "global={global}"
            );
            let args = crate::jj::JjArgs {
                global,
                ..Default::default()
            };
            crate::jj::execute(&args, &env, &mut Vec::new()).unwrap();
            let c = check_jj_with(&env, Duration::from_secs(20));
            let want = if global { &user } else { &repo };
            assert_eq!(c.status, Status::Ok, "global={global}: {}", c.detail);
            assert!(
                c.detail.ends_with(&want.display().to_string()),
                "global={global}: {}",
                c.detail
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn executable_bit() {
        let s = Scripts::new("exec");
        assert!(is_executable(&s.write("a", "true", 0o755)));
        assert!(is_executable(&s.write("b", "true", 0o700)));
        assert!(is_executable(&s.write("c", "true", 0o701)));
        assert!(!is_executable(&s.write("d", "true", 0o644)));
        assert!(!is_executable(&s.0.join("missing")));
    }

    #[cfg(unix)]
    #[test]
    fn path_lookup_prefers_an_executable_match() {
        let s = Scripts::new("lookup");
        std::fs::create_dir_all(s.0.join("one")).unwrap();
        std::fs::create_dir_all(s.0.join("two")).unwrap();
        let plain = s.write("one/yonk", "true", 0o644);
        let exe = s.write("two/yonk", "true", 0o755);
        let path = std::env::join_paths([s.0.join("one"), s.0.join("two")]).unwrap();
        assert_eq!(resolve_program("yonk", &s.0, Some(path)), Some(exe));
        // Only a non-executable match: returned, so the check can say why.
        let path = std::env::join_paths([s.0.join("one")]).unwrap();
        assert_eq!(resolve_program("yonk", &s.0, Some(path)), Some(plain));
    }

    #[cfg(unix)]
    #[test]
    fn probe_version_table() {
        let s = Scripts::new("probe");
        let short = Duration::from_millis(500);
        // Scripts that finish get a long timeout, so a loaded machine cannot
        // turn their `Done` into `TimedOut`; they return as soon as they exit.
        // Scripts that never let go (a 30 s sleep) get the short one: they
        // time out however slow the machine is.
        let long = Duration::from_secs(20);
        let cases: &[(&str, &str, Duration, Probe)] = &[
            (
                "ok",
                "echo 'yonk 9.9.9'",
                long,
                Probe::Done(Some("9.9.9".into())),
            ),
            (
                "fails",
                "echo 'yonk 9.9.9'; exit 3",
                long,
                Probe::Done(None),
            ),
            ("other", "echo 'cat 1.0'", long, Probe::Done(None)),
            ("hangs", "sleep 30", short, Probe::TimedOut),
            // Exits at once but a child keeps stdout open.
            (
                "holds-pipe",
                "sleep 30 &\necho 'yonk 1.0'",
                short,
                Probe::TimedOut,
            ),
        ];
        for (name, body, timeout, want) in cases {
            let bin = s.write(name, body, 0o755);
            let start = Instant::now();
            assert_eq!(&probe_version(&bin, *timeout), want, "for {name}");
            // Never waits out the 30 s sleep: the probe kills it.
            assert!(
                start.elapsed() < *timeout + Duration::from_secs(5),
                "{name} took {:?}",
                start.elapsed()
            );
        }
        assert_eq!(
            probe_version(&s.0.join("missing"), short),
            Probe::Done(None)
        );
    }

    /// A driver that is briefly open for writing (an install replacing it, or
    /// a child forked elsewhere that has not exec'd yet) makes exec fail with
    /// ETXTBSY. The probe retries instead of reporting "no version".
    /// Linux only: macOS execs a file that is open for writing.
    #[cfg(target_os = "linux")]
    #[test]
    fn probe_version_retries_text_file_busy() {
        let s = Scripts::new("busy");
        let bin = s.write("busy", "echo 'yonk 9.9.9'", 0o755);
        let writer = std::fs::OpenOptions::new().append(true).open(&bin).unwrap();
        // While the writable fd is open, exec really is refused.
        let err = Command::new(&bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|mut c| {
                let _ = c.wait();
            })
            .unwrap_err();
        assert!(is_text_file_busy(&err), "{err:?}");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            drop(writer);
        });
        assert_eq!(
            probe_version(&bin, Duration::from_secs(20)),
            Probe::Done(Some("9.9.9".into()))
        );
        release.join().unwrap();
    }

    #[test]
    fn is_text_file_busy_only_matches_etxtbsy() {
        assert_eq!(
            is_text_file_busy(&std::io::Error::from_raw_os_error(26)),
            cfg!(unix)
        );
        assert!(!is_text_file_busy(&std::io::Error::from_raw_os_error(2)));
        assert!(!is_text_file_busy(&std::io::Error::other("x")));
    }

    #[test]
    fn json_shape_is_stable() {
        let checks = vec![
            Check::ok("git-repo", "here"),
            Check::bad("driver", Status::Fail, "unset", SETUP_FIX),
        ];
        let v: serde_json::Value = serde_json::from_str(&to_json(&checks)).unwrap();
        assert_eq!(
            v,
            serde_json::json!({
                "schema": "yonk/doctor",
                "schema_version": 1,
                "checks": [
                    {"check": "git-repo", "status": "ok", "detail": "here", "fix": null},
                    {"check": "driver", "status": "fail", "detail": "unset", "fix": "run `yonk setup`"},
                ],
            })
        );
    }
}
