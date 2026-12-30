//! `yonk bench --driver CMD`: replay merges through an external merge driver
//! (weave, Mergiraf, ...) instead of Yonk's engine, and score it with exactly
//! the metrics Yonk gets (bead yonk-slg.7.1).
//!
//! The replay is unchanged: its second run (the [`Run::Yonk`] slot) still
//! routes Yonk's files to the `merge=yonk` attribute, but the driver git runs
//! for them is a wrapper, the yonk binary itself (`yonk bench --exec-driver
//! %O %A %B %P %L`), which runs `CMD` on git's temp files exactly as git
//! would run it as `merge.<name>.driver`: the placeholders expanded
//! (`%O %A %B` the temp files of base, ours and theirs, `%P` the path,
//! `%L` the marker size, `%%` a percent sign), `sh -c`, the result read from
//! `%A`, exit status 0 clean and anything else a conflict. Every metric
//! (conflicts removed and added over git, clean results that differ from the
//! human resolution, false clean merges flagged by `yonk check`) then comes
//! from the same inspectors and records as for Yonk.
//!
//! The wrapper adds what git lacks: a per-file timeout, and a tally of driver
//! errors. A driver that is missing (the shell's 126 or 127), times out, or
//! crashes (killed by a signal, or an exit status above 128) leaves the file
//! conflicted (the wrapper exits 1, never 0) and writes one note line on
//! stderr ([`NOTE_PREFIX`]); git passes it through, and [`DriverErrors`]
//! reads it from the run's [`MergeView::stderr`], so a retried run counts
//! once and a skipped merge not at all.
//!
//! Mergiraf has a time limit of its own (`--timeout`, in milliseconds; 10 s
//! when not given) past which it returns git's line merge. When that merge
//! conflicts, the wrapper reads Mergiraf's warning ([`MERGIRAF_GAVE_UP`]) and
//! counts the file as a `timeout` driver error, not as Mergiraf's conflict. A
//! `--driver-timeout` that is not longer than a given `--timeout` is refused.
//!
//! Metrics that carry the Yonk engine's own reasons are left out for an
//! external driver (bead yonk-s88m): a conflict it adds is never labelled
//! a refused clean merge (`refused_clean_files`, `clean_merges_refused`),
//! and a conflict it removes is never counted as removed by the version-bump
//! rule (`removed_by_bump*`). Those fields are absent from `--json`, and
//! the text report has no line for them (see [`strip_engine_verdicts`]).

use std::io::{Read, Write};
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::replay::{MergeRecord, MergeView, Run};

/// The default per-file timeout of `--driver-timeout`, in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Start of the stderr line the wrapper writes for a driver error:
/// `<prefix>\t<kind>\t<path>`.
pub const NOTE_PREFIX: &str = "yonk-bench-driver-error";

/// What Mergiraf's warning says when its own time limit ends a merge.
const MERGIRAF_GAVE_UP: &str = "took too long, falling back to Git";

/// The `--timeout` (`-t`) a Mergiraf command line gives, in milliseconds.
fn mergiraf_timeout_ms(cmd: &str) -> Option<u64> {
    if tool_name(cmd) != "mergiraf" {
        return None;
    }
    let mut words = cmd.split_whitespace();
    let mut limit = None;
    while let Some(word) = words.next() {
        let value = match word {
            "--timeout" | "-t" => words.next(),
            _ => word.strip_prefix("--timeout="),
        };
        if let Some(ms) = value.and_then(|v| v.parse().ok()) {
            limit = Some(ms);
        }
    }
    limit
}

/// An external merge driver command line and its per-file timeout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalDriver {
    pub cmd: String,
    pub timeout: Duration,
}

impl ExternalDriver {
    /// Validate `cmd` (a git merge-driver command line).
    pub fn new(cmd: &str, timeout_secs: u64) -> Result<ExternalDriver> {
        if cmd.trim().is_empty() {
            bail!("--driver needs a command line, such as `mergiraf merge %O %A %B -p %P`");
        }
        if cmd.contains(['\n', '\r', '\0']) {
            bail!("--driver must be a single-line command");
        }
        if timeout_secs == 0 {
            bail!("--driver-timeout must be at least 1 second");
        }
        // 0 is Mergiraf's "no limit": the outer one is then the only limit.
        if let Some(ms) = mergiraf_timeout_ms(cmd) {
            if ms >= timeout_secs.saturating_mul(1000) {
                bail!(
                    "--driver-timeout ({timeout_secs} s) must be longer than \
                     Mergiraf's own --timeout ({ms} ms)"
                );
            }
        }
        Ok(ExternalDriver {
            cmd: cmd.to_owned(),
            timeout: Duration::from_secs(timeout_secs),
        })
    }

    /// Add the limits this run used to a `--json` document: the per-file one,
    /// and Mergiraf's own when its command line gives it.
    pub fn add_limits_to_json(&self, doc: &mut Value) {
        let Some(obj) = doc.as_object_mut() else {
            return;
        };
        obj.insert("driver_timeout_secs".into(), json!(self.timeout.as_secs()));
        if let Some(ms) = mergiraf_timeout_ms(&self.cmd) {
            obj.insert("tool_timeout_ms".into(), json!(ms));
        }
    }

    /// The `"tool"` name of a run: the file name of `cmd`'s first word.
    pub fn tool(&self) -> String {
        tool_name(&self.cmd)
    }

    /// The `merge.yonk.driver` value git runs for each routed file: the
    /// wrapper (`yonk_bin bench --exec-driver`), carrying `cmd` with its
    /// `%` doubled so git leaves the placeholders for the wrapper.
    pub fn git_driver_line(&self, yonk_bin: &str) -> String {
        format!(
            "{} bench --driver {} --driver-timeout {} --exec-driver %O %A %B %P %L",
            sh_quote(yonk_bin),
            sh_quote(&self.cmd.replace('%', "%%")),
            self.timeout.as_secs(),
        )
    }
}

/// Make `driver` the driver of this process's replay (its Yonk run).
pub fn install(driver: ExternalDriver) -> Result<()> {
    super::replay::set_yonk_run_driver(Box::new(move |bin| driver.git_driver_line(bin)))
}

/// The file name of `cmd`'s first word (`/usr/bin/mergiraf merge ...` is
/// `mergiraf`).
pub fn tool_name(cmd: &str) -> String {
    let cmd = cmd.trim_start();
    let first = match cmd.chars().next() {
        Some(q @ ('\'' | '"')) => cmd[1..].split(q).next().unwrap_or(""),
        _ => cmd.split_whitespace().next().unwrap_or(""),
    };
    first.rsplit('/').next().unwrap_or(first).to_owned()
}

/// Why a driver run is not a merge result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverError {
    /// The command could not be run (not found, not executable).
    Missing,
    /// It ran past the per-file timeout and was killed.
    Timeout,
    /// It died from a signal or exited above 128.
    Crashed,
}

impl DriverError {
    pub fn as_str(self) -> &'static str {
        match self {
            DriverError::Missing => "missing",
            DriverError::Timeout => "timeout",
            DriverError::Crashed => "crashed",
        }
    }
}

/// What one driver run means for git: clean, conflict, or an error (which
/// git also sees as a conflict).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    Conflict,
    Error(DriverError),
}

/// [`Verdict`] of a finished driver's exit status (`sh -c`'s).
pub fn verdict(status: ExitStatus) -> Verdict {
    match status.code() {
        Some(0) => Verdict::Clean,
        Some(126 | 127) => Verdict::Error(DriverError::Missing),
        Some(c) if c > 128 => Verdict::Error(DriverError::Crashed),
        Some(_) => Verdict::Conflict,
        None => Verdict::Error(DriverError::Crashed),
    }
}

/// `cmd` with git's merge-driver placeholders replaced, each value
/// shell-quoted: `%O %A %B` (temp files), `%P` (path), `%L` (marker size),
/// `%%` (a `%`). Any other `%x` stays as written, as git leaves it.
pub fn expand(cmd: &str, files: &DriverFiles<'_>) -> String {
    let mut out = String::with_capacity(cmd.len() + 64);
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let value = match chars.peek() {
            Some('O') => Some(files.base),
            Some('A') => Some(files.ours),
            Some('B') => Some(files.theirs),
            Some('P') => Some(files.path),
            Some('L') => Some(files.marker_size),
            Some('%') => {
                chars.next();
                out.push('%');
                continue;
            }
            _ => None,
        };
        match value {
            Some(v) => {
                chars.next();
                out.push_str(&sh_quote(v));
            }
            None => out.push('%'),
        }
    }
    out
}

/// The values git passes for one file (`%O %A %B %P %L`).
#[derive(Debug, Clone, Copy)]
pub struct DriverFiles<'a> {
    pub base: &'a str,
    pub ours: &'a str,
    pub theirs: &'a str,
    pub path: &'a str,
    pub marker_size: &'a str,
}

/// The wrapper's body (`yonk bench --exec-driver`): run `driver.cmd` for one
/// file with a timeout; exit 0 only when it exited 0, else 1, after writing a
/// [`NOTE_PREFIX`] line on stderr for a driver error. Never panics.
pub fn exec(driver: &ExternalDriver, args: &[String]) -> ExitCode {
    let [base, ours, theirs, path, marker_size] = args else {
        eprintln!("yonk bench --exec-driver: expected %O %A %B %P %L");
        return ExitCode::from(1);
    };
    let files = DriverFiles {
        base,
        ours,
        theirs,
        path,
        marker_size,
    };
    let script = expand(&driver.cmd, &files);
    let verdict = if driver.tool() == "mergiraf" {
        run_mergiraf(&script, driver.timeout)
    } else {
        run_with_timeout(&script, driver.timeout)
    };
    match verdict {
        Verdict::Clean => ExitCode::SUCCESS,
        Verdict::Conflict => ExitCode::from(1),
        Verdict::Error(e) => {
            // One line, so tabs and newlines in a path can't break it.
            let path = path.replace(['\t', '\n', '\r'], " ");
            eprintln!("{NOTE_PREFIX}\t{}\t{path}", e.as_str());
            ExitCode::from(1)
        }
    }
}

/// Run `script` with `sh -c`, killing it (its whole process group on Unix)
/// once `timeout` passes. After a normal exit, any background children the
/// driver left in its process group are killed too, so they can't outlive the
/// merge, keep git's pipes open or touch the worktree later.
pub fn run_with_timeout(script: &str, timeout: Duration) -> Verdict {
    run_script(script, timeout, None)
}

/// [`run_with_timeout`] for Mergiraf: its stderr is read (and passed on), so a
/// conflict that is git's line merge after its own time limit is a timeout.
fn run_mergiraf(script: &str, timeout: Duration) -> Verdict {
    let mut stderr = Vec::new();
    let verdict = run_script(script, timeout, Some(&mut stderr));
    // Nothing to do if our own stderr is gone.
    let _ = std::io::stderr().write_all(&stderr);
    if stderr.last().is_some_and(|&b| b != b'\n') {
        eprintln!();
    }
    if verdict == Verdict::Conflict && String::from_utf8_lossy(&stderr).contains(MERGIRAF_GAVE_UP) {
        return Verdict::Error(DriverError::Timeout);
    }
    verdict
}

/// Run `script` as [`run_with_timeout`] says, collecting its stderr into
/// `capture` when given (otherwise it is inherited).
fn run_script(script: &str, timeout: Duration, capture: Option<&mut Vec<u8>>) -> Verdict {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(script).stdin(Stdio::null());
    if capture.is_some() {
        cmd.stderr(Stdio::piped());
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return Verdict::Error(DriverError::Missing),
    };
    // Read while the driver runs, so a full pipe can't stall it.
    let reader = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            bytes
        })
    });
    let verdict = wait(&mut child, timeout);
    if let (Some(into), Some(reader)) = (capture, reader) {
        *into = reader.join().unwrap_or_default();
    }
    verdict
}

/// Wait for the driver, killing it once `timeout` passes.
fn wait(child: &mut Child, timeout: Duration) -> Verdict {
    let start = Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        match try_finish(child) {
            Ok(Some(status)) => return verdict(status),
            Ok(None) => {}
            Err(_) => {
                kill(child);
                return Verdict::Error(DriverError::Crashed);
            }
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            kill(child);
            return Verdict::Error(DriverError::Timeout);
        }
        std::thread::sleep(pause.min(timeout - elapsed));
        pause = (pause * 2).min(Duration::from_millis(50));
    }
}

/// Whether the driver exited, and if so its status, reaped. On Unix the
/// leftovers of its process group are killed first, while the exited leader
/// is still an unreaped zombie: until it is reaped its pid, and so the group
/// id, cannot be reused, so the signal can only reach the driver's own group.
/// Killing the group after reaping could hit an unrelated process group that
/// took over the pid (for example another driver run in parallel).
fn try_finish(child: &mut Child) -> std::io::Result<Option<ExitStatus>> {
    #[cfg(all(
        unix,
        any(
            target_os = "android",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "illumos",
            target_os = "ios",
            target_os = "linux",
            target_os = "macos",
            target_os = "netbsd",
            target_os = "solaris"
        )
    ))]
    {
        if !exited_unreaped(child)? {
            return Ok(None);
        }
        kill_group(child);
        child.wait().map(Some)
    }
    // No non-reaping wait here: skip the group kill rather than risk
    // signalling a reused pid after `try_wait` reaped the leader.
    #[cfg(not(all(
        unix,
        any(
            target_os = "android",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "illumos",
            target_os = "ios",
            target_os = "linux",
            target_os = "macos",
            target_os = "netbsd",
            target_os = "solaris"
        )
    )))]
    {
        child.try_wait()
    }
}

/// Whether `child` has exited, without reaping it (`waitid` with `WNOWAIT`),
/// so it stays a zombie that holds its pid until `wait` reaps it.
#[cfg(all(
    unix,
    any(
        target_os = "android",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "illumos",
        target_os = "ios",
        target_os = "linux",
        target_os = "macos",
        target_os = "netbsd",
        target_os = "solaris"
    )
))]
fn exited_unreaped(child: &Child) -> std::io::Result<bool> {
    use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(waitid(WaitId::Pid(Pid::from_child(child)), options)?.is_some())
}

/// Kill `child` and, on Unix, the rest of its process group (a driver's own
/// children could otherwise keep git's output pipes open), then reap it.
/// The group is signalled before the leader is reaped, so its id is still
/// held by `child` and cannot name another group.
fn kill(child: &mut Child) {
    kill_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

/// SIGKILL the process group of `child` (it ran with `process_group(0)`, so
/// the group id is its pid). Call it only while `child` is not reaped yet:
/// after that the pid may be reused by an unrelated process group. Errors
/// (an empty group) are ignored. A no-op off Unix.
fn kill_group(child: &Child) {
    #[cfg(unix)]
    {
        use rustix::process::{kill_process_group, Pid, Signal};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    #[cfg(not(unix))]
    let _ = child;
}

/// One driver error in a replayed merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverErrorFile {
    pub commit: String,
    pub path: String,
    pub kind: String,
}

/// Driver errors per merge, read from each [`Run::Yonk`] view's stderr.
#[derive(Debug, Default)]
pub struct DriverErrors {
    by_merge: std::collections::HashMap<String, Vec<DriverErrorFile>>,
}

impl DriverErrors {
    /// Record the driver errors of `view`'s run (the last view of a merge
    /// wins, so a retried run counts once).
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run != Run::Yonk {
            return;
        }
        let files = parse_notes(&view.merge.commit, view.stderr);
        self.by_merge.insert(view.merge.commit.clone(), files);
    }

    /// The errors of the replayed merges, in commit order.
    pub fn files(&self, records: &[MergeRecord]) -> Vec<&DriverErrorFile> {
        records
            .iter()
            .filter_map(|r| self.by_merge.get(&r.commit))
            .flatten()
            .collect()
    }

    /// Add `"tool"` and the driver-error tally to a `--json` document.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord], tool: &str) {
        let files = self.files(records);
        let Some(obj) = doc.as_object_mut() else {
            return;
        };
        obj.insert("tool".into(), json!(tool));
        if let Some(summary) = obj.get_mut("summary").and_then(Value::as_object_mut) {
            summary.insert("driver_errors".into(), json!(files.len()));
        }
        obj.insert(
            "driver_errors".into(),
            Value::Array(
                files
                    .iter()
                    .map(|f| json!({ "commit": f.commit, "path": f.path, "kind": f.kind }))
                    .collect(),
            ),
        );
    }

    /// The report's driver section.
    pub fn render_text(&self, records: &[MergeRecord], tool: &str) -> String {
        let files = self.files(records);
        let mut out = format!(
            "\nmerge driver: {tool} (in place of Yonk); {} driver error(s), counted as conflicts\n",
            files.len()
        );
        for f in files {
            let short = f.commit.get(..12).unwrap_or(&f.commit);
            out.push_str(&format!("  {short} {}: {}\n", f.path, f.kind));
        }
        out
    }
}

/// JSON fields that hold the Yonk engine's own reasons for a merge result:
/// `clean_merges_refused` (summary and each merge) and `refused_clean_files`
/// (each merge). The replay of an external driver never fills them (see
/// [`super::replay::external_driver_set`]), and the bump-rule fields
/// (`removed_by_bump*`) are never added for it, so a run with `--driver`
/// leaves them all out rather than report a measured-looking 0 (bead
/// yonk-s88m). Readers already treat a missing count as 0.
pub const ENGINE_VERDICT_FIELDS: [&str; 2] = ["clean_merges_refused", "refused_clean_files"];

/// Remove [`ENGINE_VERDICT_FIELDS`] from a `--json` document's summary and
/// merges.
pub fn strip_engine_verdicts(doc: &mut Value) {
    let mut objects: Vec<&mut serde_json::Map<String, Value>> = Vec::new();
    if let Some(obj) = doc.as_object_mut() {
        for (key, v) in obj.iter_mut() {
            match (key.as_str(), v) {
                ("summary", Value::Object(s)) => objects.push(s),
                ("merges", Value::Array(ms)) => {
                    objects.extend(ms.iter_mut().filter_map(Value::as_object_mut));
                }
                _ => {}
            }
        }
    }
    for o in objects {
        for field in ENGINE_VERDICT_FIELDS {
            o.remove(field);
        }
    }
}

/// The [`NOTE_PREFIX`] lines of a merge's stderr.
pub fn parse_notes(commit: &str, stderr: &str) -> Vec<DriverErrorFile> {
    stderr
        .lines()
        .filter_map(|line| {
            let rest = line.strip_prefix(NOTE_PREFIX)?.strip_prefix('\t')?;
            let (kind, path) = rest.split_once('\t')?;
            Some(DriverErrorFile {
                commit: commit.to_owned(),
                path: path.to_owned(),
                kind: kind.to_owned(),
            })
        })
        .collect()
}

/// Quote `s` for the POSIX shell.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Yonk-engine verdict fields go from the summary and every merge;
    /// everything else stays.
    #[test]
    fn strip_engine_verdicts_removes_only_engine_fields() {
        let mut doc = json!({
            "summary": {"conflicts_added": 1, "clean_merges_refused": 1, "caught_breaks": 0},
            "merges": [
                {"commit": "a", "clean_merges_refused": 1, "refused_clean_files": ["x.js"], "conflicts_added": 1},
                {"commit": "b", "clean_merges_refused": 0, "refused_clean_files": []},
            ],
        });
        strip_engine_verdicts(&mut doc);
        assert_eq!(
            doc,
            json!({
                "summary": {"conflicts_added": 1, "caught_breaks": 0},
                "merges": [{"commit": "a", "conflicts_added": 1}, {"commit": "b"}],
            })
        );
        // Not a document: left alone, no panic.
        let mut odd = json!([1, 2]);
        strip_engine_verdicts(&mut odd);
        assert_eq!(odd, json!([1, 2]));
    }

    fn files() -> DriverFiles<'static> {
        DriverFiles {
            base: ".merge_file_O",
            ours: ".merge_file_A",
            theirs: ".merge_file_B",
            path: "src/it's.js",
            marker_size: "7",
        }
    }

    #[test]
    fn placeholders_expand_like_git() {
        let cases = [
            (
                "mergiraf merge %O %A %B -p %P",
                "mergiraf merge '.merge_file_O' '.merge_file_A' '.merge_file_B' -p 'src/it'\\''s.js'",
            ),
            ("d %A %L %%O 100%", "d '.merge_file_A' '7' %O 100%"),
            ("d %X %", "d %X %"),
        ];
        for (cmd, want) in cases {
            assert_eq!(expand(cmd, &files()), want, "{cmd}");
        }
    }

    #[test]
    fn driver_line_escapes_percent_for_git() {
        let d = ExternalDriver::new("weave-driver %O %A %B %P", 7).unwrap();
        assert_eq!(
            d.git_driver_line("/bin/yonk"),
            "'/bin/yonk' bench --driver 'weave-driver %%O %%A %%B %%P' --driver-timeout 7 --exec-driver %O %A %B %P %L"
        );
    }

    #[test]
    fn tool_is_first_word_file_name() {
        for (cmd, want) in [
            ("mergiraf merge %O %A %B", "mergiraf"),
            ("/opt/bin/weave-driver %O %A %B %P", "weave-driver"),
            ("  'x/y z' %A", "y z"),
            ("\"/a b/drv\" %A", "drv"),
        ] {
            assert_eq!(tool_name(cmd), want, "{cmd}");
        }
    }

    #[test]
    fn bad_driver_arguments_are_errors() {
        assert!(ExternalDriver::new("  ", 30).is_err());
        assert!(ExternalDriver::new("a\nb", 30).is_err());
        assert!(ExternalDriver::new("a", 0).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn verdicts_of_driver_runs() {
        let t = Duration::from_secs(10);
        assert_eq!(run_with_timeout("exit 0", t), Verdict::Clean);
        assert_eq!(run_with_timeout("exit 1", t), Verdict::Conflict);
        assert_eq!(
            run_with_timeout("yonk-no-such-driver-xyz", t),
            Verdict::Error(DriverError::Missing)
        );
        assert_eq!(
            run_with_timeout("kill -SEGV $$", t),
            Verdict::Error(DriverError::Crashed)
        );
        let start = Instant::now();
        assert_eq!(
            run_with_timeout("sleep 30", Duration::from_millis(200)),
            Verdict::Error(DriverError::Timeout)
        );
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    /// Whether process `pid` is gone (or only a zombie waiting for its reaper).
    #[cfg(target_os = "linux")]
    fn gone(pid: &str) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => true,
            Ok(stat) => stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with(['Z', 'X'])),
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn background_children_are_killed_after_a_clean_exit() {
        let dir = std::env::temp_dir().join(format!("yonk-oakt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pidfile = dir.join("pid");
        let script = format!(
            "sleep 30 >/dev/null 2>&1 & echo $! > {}; exit 0",
            sh_quote(&pidfile.to_string_lossy())
        );
        let t = Duration::from_secs(10);
        assert_eq!(run_with_timeout(&script, t), Verdict::Clean);
        let pid = std::fs::read_to_string(&pidfile).unwrap();
        let pid = pid.trim();
        assert!(!pid.is_empty());
        let start = Instant::now();
        while !gone(pid) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(gone(pid), "background child {pid} outlived the driver");
    }

    /// The exit check must not reap the driver: while it is an unreaped
    /// zombie its pid (and so its process group id) cannot be reused, which
    /// is what makes the group kill before `wait` safe.
    #[cfg(target_os = "linux")]
    #[test]
    fn exit_check_leaves_the_leader_unreaped_until_finished() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exit 3"]).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().to_string();
        let start = Instant::now();
        while !exited_unreaped(&child).unwrap() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "driver never exited"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // Exited but still a zombie: /proc keeps its entry with state Z.
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        let state = stat.rsplit_once(')').unwrap().1.trim_start();
        assert!(state.starts_with('Z'), "leader was reaped early: {state}");
        // A second check still sees it, then try_finish reaps it.
        assert!(exited_unreaped(&child).unwrap());
        let status = try_finish(&mut child).unwrap().expect("exited");
        assert_eq!(status.code(), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn try_finish_waits_for_a_running_driver() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30"]).stdin(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd.spawn().unwrap();
        assert!(try_finish(&mut child).unwrap().is_none());
        kill(&mut child);
        assert!(child.try_wait().unwrap().is_some());
    }

    #[test]
    fn notes_are_parsed_from_stderr() {
        let stderr = format!("warning: x\n{NOTE_PREFIX}\ttimeout\ta b.js\n{NOTE_PREFIX}\tbad\n");
        let notes = parse_notes("c1", &stderr);
        assert_eq!(
            notes,
            vec![DriverErrorFile {
                commit: "c1".into(),
                path: "a b.js".into(),
                kind: "timeout".into()
            }]
        );
    }
}
