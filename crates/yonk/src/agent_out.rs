//! Agent output mode (bead yonk-5ns.1): one place that decides how every yonk
//! command talks to an agent, so no command reinvents it.
//!
//! - [`OutputMode`]: `human`, `agent` or `json`, resolved once in `main` by
//!   [`parse`] from the global `--output-mode` flag, the environment and
//!   whether stdout is a terminal ([`detect`], a pure function).
//! - Agent and JSON mode are *lean*: no color (`NO_COLOR` is set for the
//!   command and anything it spawns, clap's own colors are off), no pager
//!   (`PAGER`/`GIT_PAGER` are `cat`), and [`hints`] is false so commands can
//!   drop hint lines. Human output is untouched.
//! - Budget: the global `--budget <tokens>` caps what a command prints on
//!   stdout (1 token is about 4 bytes). The output is cut at a record (line)
//!   boundary, never mid-line, and always ends with
//!   `... truncated, N more; next: --cursor <c>`; the same command with
//!   `--cursor <c>` resumes where it stopped. It works for every command
//!   without touching them: yonk runs itself once more as a child with stdout
//!   piped, then pages the child's lines ([`page`]). Exit code and stderr pass
//!   through unchanged.
//!
//! Detection is env-only and deterministic (no network, no process probing).

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::process::{Command, ExitCode, Stdio};
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use clap::{ArgMatches, Args, ColorChoice, CommandFactory, FromArgMatches, ValueEnum};

/// How yonk formats what it prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    /// A person at a terminal: colors where the command has them, hints.
    Human,
    /// An agent harness: no color, no pager, no hints, one line per record.
    Agent,
    /// The command's own `--json` was given: one JSON document per line.
    Json,
}

impl OutputMode {
    /// Agent and JSON output: no color, no pager, no hint lines.
    pub fn is_lean(self) -> bool {
        self != OutputMode::Human
    }
}

/// `--output-mode`: `auto` (the default) detects; the others force a mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum ModeChoice {
    #[default]
    Auto,
    Human,
    Agent,
}

/// Global flags shared by every command (flattened into the top-level CLI).
#[derive(Args, Debug, Default)]
pub struct OutArgs {
    /// Output for a person or an agent. `auto` picks agent output when stdout
    /// is not a terminal and an agent harness is detected (CLAUDECODE,
    /// CODEX_*, CURSOR_AGENT, GEMINI_CLI, AIDER_*), or YONK_AGENT=1;
    /// YONK_AGENT=0 forces human output.
    #[arg(long, global = true, value_enum, default_value_t = ModeChoice::Auto)]
    pub output_mode: ModeChoice,
    /// Cap stdout at about this many tokens (1 token ~ 4 bytes), cut at a
    /// line; a final `... truncated, N more; next: --cursor <c>` line says how
    /// to get the rest.
    #[arg(long, global = true, value_name = "TOKENS",
          value_parser = clap::value_parser!(u64).range(1..))]
    pub budget: Option<u64>,
    /// Resume output cut by `--budget`: pass the cursor its last line printed,
    /// with the same command and arguments.
    #[arg(long, global = true, value_name = "CURSOR")]
    pub cursor: Option<String>,
}

/// Env var naming an explicit agent-mode override (`1` on, `0` off).
const YONK_AGENT: &str = "YONK_AGENT";
/// Set by the paging parent on its child, so the child prints everything.
const PAGE_CHILD: &str = "YONK_PAGE_CHILD";
/// Set by the paging parent on its child to the mode it resolved (`human` or
/// `agent`). A variable of its own, so the child keeps the caller's
/// `YONK_AGENT`, which commands also read as the agent id.
const PAGE_MODE: &str = "YONK_PAGE_MODE";
/// Harness markers matched exactly.
const AGENT_VARS: &[&str] = &["CLAUDECODE", "CURSOR_AGENT", "GEMINI_CLI"];
/// Harness markers matched by prefix.
const AGENT_PREFIXES: &[&str] = &["CODEX_", "AIDER_"];

/// Resolve the output mode. Pure: `env` is a snapshot of the environment.
///
/// In order: the command's `--json` wins; then `--output-mode human|agent`;
/// then `YONK_AGENT=0|1` (also `false|true`, `no|yes`); then a terminal on
/// stdout means human; then any set harness marker means agent.
pub fn detect(
    choice: ModeChoice,
    json: bool,
    stdout_tty: bool,
    env: &[(OsString, OsString)],
) -> OutputMode {
    if json {
        return OutputMode::Json;
    }
    match choice {
        ModeChoice::Human => return OutputMode::Human,
        ModeChoice::Agent => return OutputMode::Agent,
        ModeChoice::Auto => {}
    }
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    match get(YONK_AGENT).and_then(|v| v.to_str()).map(str::trim) {
        Some("1" | "true" | "yes") => return OutputMode::Agent,
        Some("0" | "false" | "no") => return OutputMode::Human,
        _ => {}
    }
    if stdout_tty {
        return OutputMode::Human;
    }
    let harness = env.iter().any(|(k, v)| {
        let Some(k) = k.to_str() else { return false };
        !v.is_empty()
            && (AGENT_VARS.contains(&k) || AGENT_PREFIXES.iter().any(|p| k.starts_with(p)))
    });
    if harness {
        OutputMode::Agent
    } else {
        OutputMode::Human
    }
}

static MODE: OnceLock<OutputMode> = OnceLock::new();

/// The mode `main` resolved (human before that, e.g. in unit tests).
pub fn mode() -> OutputMode {
    MODE.get().copied().unwrap_or(OutputMode::Human)
}

/// The file this paging child hands its stats view records to (the parent's
/// `YONK_PAGE_VIEWS`); `None` outside a paging child.
static PAGE_VIEWS_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();

/// See [`PAGE_VIEWS_FILE`].
pub fn page_views_file() -> Option<&'static std::path::Path> {
    PAGE_VIEWS_FILE.get().map(|p| p.as_path())
}

/// Whether to print `hint:` lines (human mode only).
pub fn hints() -> bool {
    !mode().is_lean()
}

/// Whether a view may color stdout: human mode, `NO_COLOR` unset or empty,
/// and stdout a terminal. Views call this instead of checking themselves.
pub fn color() -> bool {
    color_for(
        mode(),
        std::env::var_os("NO_COLOR").as_deref(),
        std::io::stdout().is_terminal(),
    )
}

/// [`color`] as a pure function of its inputs.
fn color_for(mode: OutputMode, no_color: Option<&std::ffi::OsStr>, stdout_tty: bool) -> bool {
    mode == OutputMode::Human && no_color.map_or(true, |v| v.is_empty()) && stdout_tty
}

/// The parsed global flags plus the resolved mode.
pub struct Session {
    pub mode: OutputMode,
    budget: Option<u64>,
    cursor: Option<String>,
}

/// Parse the CLI (clap colors off when the environment already says agent),
/// resolve the mode and set the lean environment. A usage error (or
/// `--help`/`--version`) comes back as the clap error for the caller to report.
pub fn parse<T: CommandFactory + FromArgMatches>(
    out: impl Fn(&T) -> &OutArgs,
) -> Result<(T, Session), clap::Error> {
    let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let argv: Vec<OsString> = std::env::args_os().collect();
    let tty = std::io::stdout().is_terminal();
    let child = std::env::var_os(PAGE_CHILD).is_some_and(|v| v == "1");
    let forced = if child { page_mode(&env) } else { None };
    let early = detect(forced.unwrap_or(early_choice(&argv)), false, tty, &env);
    let mut cmd = T::command();
    if early.is_lean() {
        cmd = cmd.color(ColorChoice::Never);
    }
    let matches = cmd.try_get_matches_from(&argv)?;
    let cli = T::from_arg_matches(&matches)?;
    let args = out(&cli);
    let choice = forced.unwrap_or(args.output_mode);
    let mode = detect(choice, wants_json(&matches), tty, &env);
    let _ = MODE.set(mode);
    if let Some(side) = std::env::var_os(crate::stats_cmd::PAGE_VIEWS) {
        if child {
            let _ = PAGE_VIEWS_FILE.set(side.into());
        }
        // Not for processes this one starts: only this command's views go there.
        // Single-threaded here, before any command runs.
        std::env::remove_var(crate::stats_cmd::PAGE_VIEWS);
    }
    if mode.is_lean() {
        // Single-threaded here, before any command runs.
        std::env::set_var("NO_COLOR", "1");
        std::env::set_var("PAGER", "cat");
        std::env::set_var("GIT_PAGER", "cat");
        std::env::remove_var("CLICOLOR_FORCE");
    }
    let session = Session {
        mode,
        budget: if child { None } else { args.budget },
        cursor: if child { None } else { args.cursor.clone() },
    };
    Ok((cli, session))
}

/// The mode a paging parent passed its child in `YONK_PAGE_MODE`, if any.
fn page_mode(env: &[(OsString, OsString)]) -> Option<ModeChoice> {
    let (_, v) = env.iter().find(|(k, _)| k == PAGE_MODE)?;
    match v.to_str()? {
        "human" => Some(ModeChoice::Human),
        "agent" => Some(ModeChoice::Agent),
        _ => None,
    }
}

/// `--output-mode` as written on the raw command line, for clap's own colors
/// (needed before clap has parsed anything).
fn early_choice(argv: &[OsString]) -> ModeChoice {
    let mut it = argv.iter().filter_map(|a| a.to_str());
    while let Some(a) = it.next() {
        let v = match a.strip_prefix("--output-mode") {
            Some("") => it.next(),
            Some(rest) => rest.strip_prefix('='),
            None => continue,
        };
        return ModeChoice::from_str(v.unwrap_or(""), true).unwrap_or_default();
    }
    ModeChoice::Auto
}

/// Whether the (innermost) subcommand has a `--json` flag that is on.
fn wants_json(m: &ArgMatches) -> bool {
    let mut m = m;
    loop {
        if let Ok(Some(true)) = m.try_get_one::<bool>("json") {
            return true;
        }
        match m.subcommand() {
            Some((_, sub)) => m = sub,
            None => return false,
        }
    }
}

impl Session {
    /// With `--budget` or `--cursor`, run this same command as a child and
    /// print one page of its stdout; returns the exit code to end with.
    /// Without them, `None`: the caller runs the command itself.
    pub fn paginate(&self) -> Option<ExitCode> {
        if self.budget.is_none() && self.cursor.is_none() {
            return None;
        }
        Some(match self.run_paged() {
            Ok(code) => code,
            Err(err) => {
                eprintln!("yonk: {err:#}");
                ExitCode::from(2)
            }
        })
    }

    fn run_paged(&self) -> Result<ExitCode> {
        let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
        let key = args_key(&argv);
        let start = match &self.cursor {
            Some(c) => Cursor::parse(c)?.resume(key)?,
            None => 0,
        };
        let exe = std::env::current_exe().context("finding the yonk executable")?;
        let force = if self.mode == OutputMode::Human {
            "human"
        } else {
            "agent"
        };
        // The mode goes in its own variable: `YONK_AGENT` stays the caller's,
        // since commands read it as the agent id too.
        // The child hands its stats view records over in this file, so the
        // tokens-saved meter counts the page printed, not the whole output.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let side = std::env::temp_dir().join(format!(
            "yonk-page-views-{}-{nanos}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&side);
        let child = Command::new(exe)
            .args(&argv)
            .env(PAGE_CHILD, "1")
            .env(PAGE_MODE, force)
            .env(crate::stats_cmd::PAGE_VIEWS, &side)
            .stdin(Stdio::inherit())
            .stderr(Stdio::inherit())
            .stdout(Stdio::piped())
            .output()
            .context("running yonk for --budget")?;
        let text = String::from_utf8_lossy(&child.stdout);
        let text = if self.mode.is_lean() {
            strip_ansi(&text)
        } else {
            text.into_owned()
        };
        let budget_bytes = self.budget.map_or(u64::MAX, |t| t.saturating_mul(4));
        let page = page(&text, start, budget_bytes, key);
        let mut stdout = std::io::stdout().lock();
        // A closed pipe (`... | head -1`) is not an error.
        let _ = stdout.write_all(page.as_bytes());
        let _ = stdout.flush();
        // A `--cursor` page continues a command whose first page already
        // counted git's estimate: count it once per command, not per page.
        crate::stats_cmd::record_paged_views(&side, page.len(), self.cursor.is_some());
        Ok(match child.status.code() {
            Some(c) => ExitCode::from(u8::try_from(c).unwrap_or(2)),
            None => ExitCode::from(2),
        })
    }
}

/// One page of `text` (records = lines), starting at record `start`, keeping
/// whole records while their bytes fit in `budget_bytes`. At least one record
/// is kept, so paging always moves forward. When records remain, the page
/// ends with the `... truncated, N more; next: --cursor <c>` line.
pub fn page(text: &str, start: usize, budget_bytes: u64, key: u32) -> String {
    let records: Vec<&str> = text.split_inclusive('\n').collect();
    let rest = records.get(start..).unwrap_or(&[]);
    let mut out = String::new();
    let mut used: u64 = 0;
    let mut taken = 0;
    for r in rest {
        let len = r.len() as u64;
        if taken > 0 && used.saturating_add(len) > budget_bytes {
            break;
        }
        used += len;
        taken += 1;
        out.push_str(r);
    }
    if taken < rest.len() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        let next = Cursor {
            offset: start + taken,
            key,
        };
        let more = rest.len() - taken;
        out.push_str(&format!(
            "... truncated, {more} more; next: --cursor {next}\n"
        ));
    }
    out
}

/// Where a budgeted page stopped: the next record, plus a hash of the
/// command line so a cursor is not replayed on a different command.
#[derive(Debug, PartialEq, Eq)]
pub struct Cursor {
    pub offset: usize,
    pub key: u32,
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{:08x}", self.offset, self.key)
    }
}

impl Cursor {
    pub fn parse(s: &str) -> Result<Cursor> {
        let bad = || format!("invalid --cursor {s:?}: pass the cursor a truncated line printed");
        let (off, key) = s.trim().split_once('.').with_context(bad)?;
        let offset = off.parse().ok().with_context(bad)?;
        if key.len() != 8 {
            bail!(bad());
        }
        let key = u32::from_str_radix(key, 16).ok().with_context(bad)?;
        Ok(Cursor { offset, key })
    }

    /// The offset, if the cursor came from this same command line.
    fn resume(&self, key: u32) -> Result<usize> {
        if self.key != key {
            bail!(
                "--cursor {self} came from a different command or arguments; \
                 rerun the same command, or drop --cursor to start over"
            );
        }
        Ok(self.offset)
    }
}

/// FNV-1a over the arguments, minus `--budget`/`--cursor` and their values,
/// so a cursor resumes with any budget but only on the same command.
pub fn args_key(argv: &[OsString]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut skip_value = false;
    for a in argv {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        let s = a.to_string_lossy();
        if s == "--budget" || s == "--cursor" {
            skip_value = true;
            continue;
        }
        if s.starts_with("--budget=") || s.starts_with("--cursor=") {
            continue;
        }
        for b in s.bytes().chain([0]) {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
    }
    h
}

/// `text` without ANSI escape sequences (CSI `ESC [ ... final`, OSC
/// `ESC ] ... BEL|ESC \`, `ESC ( B`-style and two-byte escapes). A code never
/// spans a newline, and a malformed or cut one never takes the text after it:
/// a dropped line is something an agent never learns it missed.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('\x1b') {
        out.push_str(before);
        rest = &after[escape_len(after.as_bytes())..];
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

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    /// The paging child's mode comes from `YONK_PAGE_MODE`; anything else
    /// (including `YONK_AGENT`, which may be an agent id) is not read.
    #[test]
    fn page_mode_reads_its_own_variable() {
        type Case<'a> = (&'a [(&'a str, &'a str)], Option<ModeChoice>);
        let cases: &[Case] = &[
            (&[("YONK_PAGE_MODE", "human")], Some(ModeChoice::Human)),
            (&[("YONK_PAGE_MODE", "agent")], Some(ModeChoice::Agent)),
            (&[("YONK_PAGE_MODE", "junk")], None),
            (&[("YONK_AGENT", "1")], None),
            (&[], None),
        ];
        for (pairs, want) in cases {
            assert_eq!(page_mode(&env(pairs)), *want, "{pairs:?}");
        }
    }

    #[test]
    fn color_table() {
        use OutputMode::{Agent, Human, Json};
        let set = Some(std::ffi::OsStr::new("1"));
        let empty = Some(std::ffi::OsStr::new(""));
        // (mode, NO_COLOR, tty, color)
        let cases = [
            (Human, None, true, true),
            (Human, empty, true, true),
            (Human, set, true, false),
            (Human, None, false, false),
            (Agent, None, true, false),
            (Json, None, true, false),
            (Agent, set, false, false),
        ];
        for (mode, no_color, tty, want) in cases {
            assert_eq!(
                color_for(mode, no_color, tty),
                want,
                "{mode:?} {no_color:?} {tty}"
            );
        }
    }

    #[test]
    fn detection_table() {
        use ModeChoice::{Agent as FA, Auto, Human as FH};
        use OutputMode::{Agent, Human, Json};
        // (name, flag, --json, stdout tty, env, expected)
        type Case<'a> = (
            &'a str,
            ModeChoice,
            bool,
            bool,
            &'a [(&'a str, &'a str)],
            OutputMode,
        );
        #[rustfmt::skip]
        let cases: &[Case] = &[
            ("plain pipe", Auto, false, false, &[], Human),
            ("plain tty", Auto, false, true, &[], Human),
            ("claude code, pipe", Auto, false, false, &[("CLAUDECODE", "1")], Agent),
            ("claude code, tty", Auto, false, true, &[("CLAUDECODE", "1")], Human),
            ("codex prefix", Auto, false, false, &[("CODEX_SANDBOX", "seatbelt")], Agent),
            ("cursor agent", Auto, false, false, &[("CURSOR_AGENT", "1")], Agent),
            ("gemini cli", Auto, false, false, &[("GEMINI_CLI", "1")], Agent),
            ("aider prefix", Auto, false, false, &[("AIDER_MODEL", "x")], Agent),
            ("empty marker ignored", Auto, false, false, &[("CLAUDECODE", "")], Human),
            ("unrelated var", Auto, false, false, &[("CODEXX", "1"), ("HOME", "/h")], Human),
            ("bare prefix name only", Auto, false, false, &[("CODEX", "1")], Human),
            ("YONK_AGENT=1 pipe", Auto, false, false, &[("YONK_AGENT", "1")], Agent),
            ("YONK_AGENT=1 tty", Auto, false, true, &[("YONK_AGENT", "1")], Agent),
            ("YONK_AGENT=true", Auto, false, false, &[("YONK_AGENT", "true")], Agent),
            ("YONK_AGENT=0 beats harness", Auto, false, false, &[("CLAUDECODE", "1"), ("YONK_AGENT", "0")], Human),
            ("YONK_AGENT=junk ignored", Auto, false, false, &[("YONK_AGENT", "maybe"), ("GEMINI_CLI", "1")], Agent),
            ("flag human beats env", FH, false, false, &[("YONK_AGENT", "1")], Human),
            ("flag agent beats YONK_AGENT=0", FA, false, true, &[("YONK_AGENT", "0")], Agent),
            ("--json wins", FH, true, true, &[], Json),
            ("--json in agent env", Auto, true, false, &[("CLAUDECODE", "1")], Json),
        ];
        for (name, flag, json, tty, vars, want) in cases {
            assert_eq!(detect(*flag, *json, *tty, &env(vars)), *want, "{name}");
        }
    }

    #[test]
    fn lean_modes() {
        assert!(!OutputMode::Human.is_lean());
        assert!(OutputMode::Agent.is_lean());
        assert!(OutputMode::Json.is_lean());
    }

    #[test]
    fn early_choice_reads_raw_flag() {
        let argv = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
        let cases: &[(&[&str], ModeChoice)] = &[
            (&["yonk", "status"], ModeChoice::Auto),
            (
                &["yonk", "--output-mode", "agent", "find"],
                ModeChoice::Agent,
            ),
            (&["yonk", "find", "--output-mode=human"], ModeChoice::Human),
            (&["yonk", "--output-mode=bogus"], ModeChoice::Auto),
            (&["yonk", "--output-mode"], ModeChoice::Auto),
        ];
        for (a, want) in cases {
            assert_eq!(early_choice(&argv(a)), *want, "{a:?}");
        }
    }

    const KEY: u32 = 0xdead_beef;

    /// Pages `text` to the end with `budget_bytes`, following each cursor.
    fn all_pages(text: &str, budget_bytes: u64) -> Vec<String> {
        let mut pages = Vec::new();
        let mut start = 0;
        loop {
            let p = page(text, start, budget_bytes, KEY);
            let next = p.lines().last().and_then(|l| l.split("--cursor ").nth(1));
            match next {
                Some(c) => {
                    let c = Cursor::parse(c).unwrap();
                    assert!(c.offset > start, "paging moves forward");
                    start = c.resume(KEY).unwrap();
                    pages.push(p);
                }
                None => {
                    pages.push(p);
                    return pages;
                }
            }
        }
    }

    #[test]
    fn budget_cuts_at_record_boundary() {
        let text = "aaaa\nbbbb\ncccc\ndddd\n"; // 4 records of 5 bytes
        let cases: &[(u64, &str)] = &[
            (1000, "aaaa\nbbbb\ncccc\ndddd\n"),
            (20, "aaaa\nbbbb\ncccc\ndddd\n"),
            (
                19,
                "aaaa\nbbbb\ncccc\n... truncated, 1 more; next: --cursor 3.deadbeef\n",
            ),
            (
                12,
                "aaaa\nbbbb\n... truncated, 2 more; next: --cursor 2.deadbeef\n",
            ),
            // Smaller than one record: still one record, never an empty page.
            (
                1,
                "aaaa\n... truncated, 3 more; next: --cursor 1.deadbeef\n",
            ),
        ];
        for (budget, want) in cases {
            assert_eq!(page(text, 0, *budget, KEY), *want, "budget {budget}");
        }
    }

    #[test]
    fn cursor_resume_covers_everything_once() {
        let text: String = (0..37).map(|i| format!("record {i}\n")).collect();
        for budget in [1, 9, 10, 25, 64, 1000] {
            let pages = all_pages(&text, budget);
            let joined: String = pages
                .iter()
                .flat_map(|p| p.lines())
                .filter(|l| !l.starts_with("... truncated"))
                .map(|l| format!("{l}\n"))
                .collect();
            assert_eq!(joined, text, "budget {budget}");
            // Every page but the last says it was cut; none is cut silently.
            for p in &pages[..pages.len() - 1] {
                assert!(p.contains("... truncated, "), "budget {budget}: {p}");
            }
        }
    }

    #[test]
    fn page_edge_cases() {
        assert_eq!(page("", 0, 4, KEY), "");
        assert_eq!(page("a\nb\n", 5, 4, KEY), "", "cursor past the end");
        // A last line without a newline still gets its own trailer line.
        assert_eq!(
            page("abcdef\nxyz", 0, 2, KEY),
            "abcdef\n... truncated, 1 more; next: --cursor 1.deadbeef\n"
        );
        assert_eq!(page("abcdef\nxyz", 1, 2, KEY), "xyz");
    }

    #[test]
    fn cursor_parse_and_key() {
        let c = Cursor {
            offset: 42,
            key: 0xab,
        };
        assert_eq!(c.to_string(), "42.000000ab");
        assert_eq!(Cursor::parse("42.000000ab").unwrap(), c);
        for bad in [
            "",
            "42",
            "x.000000ab",
            "42.ab",
            "42.zzzzzzzz",
            "-1.000000ab",
        ] {
            assert!(Cursor::parse(bad).is_err(), "{bad:?}");
        }
        assert!(c.resume(0xab).is_ok());
        assert!(c.resume(0xac).is_err(), "other command");
    }

    #[test]
    fn args_key_ignores_budget_and_cursor() {
        let k = |a: &[&str]| args_key(&a.iter().map(OsString::from).collect::<Vec<_>>());
        let base = k(&["find", "get_*"]);
        assert_eq!(base, k(&["find", "get_*", "--budget", "50"]));
        assert_eq!(base, k(&["--budget=9", "find", "--cursor", "3.x", "get_*"]));
        assert_ne!(base, k(&["find", "set_*"]));
        assert_ne!(k(&["ab", "c"]), k(&["a", "bc"]));
    }

    #[test]
    fn strip_ansi_removes_escapes() {
        let cases = [
            ("plain\n", "plain\n"),
            ("\x1b[1;32mok\x1b[0m done", "ok done"),
            ("\x1b]8;;http://x\x07link\x1b]8;;\x1b\\", "link"),
            ("a\x1b(Bb", "ab"),
            ("é \x1b[2K→", "é →"),
        ];
        for (input, want) in cases {
            assert_eq!(strip_ansi(input), want, "{input:?}");
        }
    }

    /// A malformed code never takes the text or the lines after it.
    #[test]
    fn strip_ansi_keeps_text_after_a_malformed_code() {
        let cases = [
            ("\x1b]0;t\nb\nc\n", "0;t\nb\nc\n"),
            ("\x1b]0;t\x1b[31mred", "0;tred"),
            ("\x1b]0;t", "0;t"),
            ("\x1b[31\nb\n", "\nb\n"),
            ("\x1b[31\r\nb\n", "\r\nb\n"),
            ("\x1b[31é", "é"),
            ("\x1b[31\x1b[0mx", "x"),
            ("\x1b\n", "\n"),
            ("\x1b(\n", "\n"),
            ("\x1b(é", "é"),
            ("\x1bé", "é"),
            ("\x1b\x1b[31mx", "x"),
            ("a\x1b", "a"),
            ("a\x1b[", "a"),
            ("a\x1b(", "a"),
        ];
        for (input, want) in cases {
            assert_eq!(strip_ansi(input), want, "{input:?}");
        }
    }
}

/// Property test (bead yonk-6n4d2): paged output loses no line and cuts no
/// character, whatever the text and the budget.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
    };
    use std::cell::Cell;

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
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

    // ---- generators ----

    /// A piece of a line without ESC or newline; some look like the rest of a
    /// code. None spells the `... truncated` trailer: a last line that
    /// imitates it is ambiguous to any reader.
    fn piece() -> impl Strategy<Value = String> {
        let short = || {
            select(
                &[
                    "", "a", "fn x()", "é", "日本", "🦀", "e\u{301}", "\t", "\r", "[31m", "]0;",
                ][..],
            )
        };
        prop_oneof![
            30 => short().prop_map(str::to_string),
            1 => short().prop_map(|s| s.repeat(4096 / s.len().max(1))),
        ]
    }

    /// A complete ANSI code.
    fn code() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            3 => select(&["\x1b[0m", "\x1b[1;32m", "\x1b[2K", "\x1b[?25l", "\x1b[38:5:1m"][..]),
            2 => select(
                &[
                    "\x1b]0;é t\x07",
                    "\x1b]0;é\x1b\\",
                    "\x1b]8;;http://x\x07",
                    "\x1b]8;;\x1b\\",
                ][..]
            ),
            1 => Just("\x1b(B"),
            1 => select(&["\x1b7", "\x1b="][..]),
        ]
    }

    /// Up to 40 lines, as `(plain, coded)`: the same text without and with
    /// complete codes between its pieces.
    fn document() -> impl Strategy<Value = (String, String)> {
        let codes = || prop::option::weighted(0.3, code());
        let line = (
            prop::collection::vec((codes(), piece()), 0..8),
            codes(),
            select(&["\n", "\n", "\r\n"][..]),
        );
        (prop::collection::vec(line, 0..40), any::<bool>()).prop_map(|(lines, terminated)| {
            let (mut plain, mut coded) = (String::new(), String::new());
            let last = lines.len().saturating_sub(1);
            for (i, (pieces, tail, end)) in lines.into_iter().enumerate() {
                for (code, piece) in pieces {
                    coded.push_str(code.unwrap_or(""));
                    coded.push_str(&piece);
                    plain.push_str(&piece);
                }
                coded.push_str(tail.unwrap_or(""));
                if i < last || terminated {
                    coded.push_str(end);
                    plain.push_str(end);
                }
            }
            (plain, coded)
        })
    }

    /// Truncated documents, and fragments of codes joined at random.
    fn garbage() -> impl Strategy<Value = String> {
        let cut = (document(), any::<Index>()).prop_map(|((_, mut text), at)| {
            let mut at = at.index(text.len() + 1);
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            text.truncate(at);
            text
        });
        let fragment = prop_oneof![
            8 => select(
                &[
                    "\x1b", "\x1b[", "\x1b[31", "\x1b]", "\x1b]8;;x", "\x1b(", "\x07", "\\", "\n",
                    "\r\n", "é", "m",
                ][..]
            )
            .prop_map(str::to_string),
            1 => any::<char>().prop_map(String::from),
        ];
        prop_oneof![
            1 => cut,
            2 => prop::collection::vec(fragment, 0..60).prop_map(|f| f.concat()),
        ]
    }

    fn budget() -> impl Strategy<Value = u64> {
        prop_oneof![
            1 => Just(0),
            1 => 0..10u64,
            2 => 0..200u64,
            2 => 0..10_000u64,
            1 => Just(u64::MAX),
        ]
    }

    // ---- helpers ----

    fn records(text: &str) -> usize {
        text.split_inclusive('\n').count()
    }

    /// Read `text` page by page as an agent would, following each trailer;
    /// returns the pages without their trailers.
    fn follow(text: &str, budget: u64, key: u32) -> Result<Vec<String>, TestCaseError> {
        let total = records(text);
        let mut bodies = Vec::new();
        let mut start = 0;
        // Bounded, so that a page without progress fails instead of hanging.
        for _ in 0..=total {
            let mut body = page(text, start, budget, key);
            let last = body.split_inclusive('\n').next_back().unwrap_or("");
            let Some(trailer) = last.strip_prefix("... truncated, ") else {
                bodies.push(body);
                return Ok(bodies);
            };
            let hint = trailer
                .strip_suffix('\n')
                .and_then(|t| t.split_once(" more; next: --cursor "));
            prop_assert!(hint.is_some(), "bad trailer {last:?}");
            let (more, cursor) = hint.unwrap();
            let next = Cursor::parse(cursor).and_then(|c| c.resume(key));
            prop_assert!(next.is_ok(), "bad cursor in {last:?}");
            let next = next.unwrap();
            let more = more.parse::<usize>().ok();
            body.truncate(body.len() - last.len());
            prop_assert!(next > start, "no progress from record {start}");
            prop_assert_eq!(next, start + records(&body));
            prop_assert_eq!(more, total.checked_sub(next));
            bodies.push(body);
            start = next;
        }
        Err(TestCaseError::fail("more pages than records"))
    }

    /// Whether `text` has `intro`, then bytes that `inside` accepts, then a
    /// line end: a code cut short by the end of its line.
    fn cut_by_newline(text: &str, intro: &str, inside: fn(char) -> bool) -> bool {
        text.match_indices(intro).any(|(at, _)| {
            let rest = text[at + intro.len()..].trim_start_matches(inside);
            rest.starts_with('\n') || rest.starts_with("\r\n")
        })
    }

    // ---- properties ----

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn pages_give_every_line_once_in_order(
            (plain, coded) in document(),
            garbage in garbage(),
            budget in budget(),
            key in any::<u32>(),
        ) {
            for text in [plain, coded, garbage] {
                let bodies = follow(&text, budget, key)?;
                // Exactly: CRLF and a missing last newline count too.
                prop_assert_eq!(bodies.concat(), text);
                for body in &bodies[..bodies.len() - 1] {
                    prop_assert!(body.ends_with('\n'), "cut mid-line: {body:?}");
                }
            }
        }

        #[test]
        fn pages_fit_and_progress(
            (plain, coded) in document(),
            garbage in garbage(),
            budget in budget(),
            key in any::<u32>(),
        ) {
            for text in [plain, coded, garbage] {
                if text.is_empty() {
                    continue;
                }
                let bodies = follow(&text, budget, key)?;
                for (i, body) in bodies.iter().enumerate() {
                    let len = body.len() as u64;
                    prop_assert!(!body.is_empty(), "page {i} has no record");
                    prop_assert!(
                        len <= budget || records(body) == 1,
                        "page {i} has {len} bytes for a budget of {budget}"
                    );
                    if let Some(next) = bodies.get(i + 1) {
                        let next = next.split_inclusive('\n').next().unwrap_or("");
                        prop_assert!(
                            len.saturating_add(next.len() as u64) > budget,
                            "page {i} stopped early"
                        );
                    }
                }
            }
        }

        #[test]
        fn strip_ansi_removes_exactly_the_codes(
            (plain, coded) in document(),
            budget in budget(),
            key in any::<u32>(),
        ) {
            prop_assert_eq!(&strip_ansi(&plain), &plain);
            let stripped = strip_ansi(&coded);
            prop_assert_eq!(&stripped, &plain);
            // What `run_paged` does with a lean child's output.
            prop_assert_eq!(follow(&stripped, budget, key)?.concat(), plain);
        }

        #[test]
        fn strip_ansi_loses_no_line_of_garbage(text in garbage()) {
            let out = strip_ansi(&text);
            prop_assert!(!out.contains('\x1b'), "ESC left in {out:?}");
            prop_assert_eq!(&strip_ansi(&out), &out);
            // No code reaches into the next line.
            let by_line: String = text.split_inclusive('\n').map(strip_ansi).collect();
            prop_assert_eq!(&by_line, &out);
            prop_assert_eq!(out.matches('\n').count(), text.matches('\n').count());
            // Only an OSC payload may hold non-ASCII characters.
            if !text.contains("\x1b]") {
                let wide = |s: &str| s.chars().filter(|c| !c.is_ascii()).collect::<String>();
                prop_assert_eq!(wide(&out), wide(&text));
            }
        }

        #[test]
        fn never_panics(
            text in garbage(),
            start in prop_oneof![0..80usize, any::<usize>(), Just(usize::MAX)],
            budget in budget(),
            key in any::<u32>(),
            (offset, tail) in (any::<u128>(), any::<String>()),
        ) {
            strip_ansi(&text);
            page(&text, start, budget, key);
            for cursor in [text, format!("{offset}.{tail}"), format!("{start}.{key:08x}")] {
                let _ = Cursor::parse(&cursor);
            }
        }
    }

    /// The properties above can't pass vacuously: the generators reach every
    /// outcome often enough.
    #[test]
    fn generator_reaches_every_outcome() {
        const WHAT: [&str; 14] = [
            "several pages",
            "one page",
            "a record over the budget",
            "budget 0 with several records",
            "CRLF",
            "non-ASCII",
            "last line without a newline",
            "CSI code",
            "OSC code",
            "nF code",
            "two-byte code",
            "OSC cut by a newline",
            "CSI cut by a newline",
            "a very long line",
        ];
        let seen: [Cell<u32>; WHAT.len()] = Default::default();
        let count = |i: usize, hit: bool| seen[i].set(seen[i].get() + u32::from(hit));
        let config = config();
        let least = config.cases / 50;
        TestRunner::new(config)
            .run(
                &(document(), garbage(), budget()),
                |((plain, coded), garbage, budget)| {
                    let pages = follow(&plain, budget, 0)?.len();
                    let longest = plain.split_inclusive('\n').map(str::len).max().unwrap_or(0);
                    count(0, pages > 1);
                    count(1, pages == 1 && !plain.is_empty());
                    count(2, longest as u64 > budget);
                    count(3, budget == 0 && records(&plain) > 1);
                    count(4, plain.contains("\r\n"));
                    count(5, !plain.is_ascii());
                    count(6, !plain.is_empty() && !plain.ends_with('\n'));
                    count(7, coded.contains("\x1b["));
                    count(8, coded.contains("\x1b]"));
                    count(9, coded.contains("\x1b("));
                    count(10, coded.contains("\x1b7") || coded.contains("\x1b="));
                    let payload = |c: char| !matches!(c, '\r' | '\n' | '\x07' | '\x1b');
                    count(11, cut_by_newline(&garbage, "\x1b]", payload));
                    let parameter = |c: char| (' '..='?').contains(&c);
                    count(12, cut_by_newline(&garbage, "\x1b[", parameter));
                    count(13, longest > 4000);
                    Ok(())
                },
            )
            .unwrap();
        for (what, seen) in WHAT.iter().zip(&seen) {
            assert!(seen.get() >= least, "{what}: {} of {least}", seen.get());
        }
    }
}
