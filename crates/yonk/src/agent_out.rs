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
/// `ESC ] ... BEL|ESC \`, `ESC ( B`-style and two-byte escapes).
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // nF escapes (`ESC ( B`): intermediates, then one final byte.
            Some(' '..='/') => {
                for c in chars.by_ref() {
                    if !(' '..='/').contains(&c) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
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
}
