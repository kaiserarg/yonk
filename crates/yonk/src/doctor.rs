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
//!   And it warns about each `merge=<driver>` the repo's `.gitattributes` files
//!   name that this clone has no `merge.<driver>.driver` for (yonk-cw5k9.19):
//!   git then falls back to its line merge, silently, and Yonk stays out.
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
    checks.push(with_missing_drivers(
        check_attributes(top.as_deref()),
        top.as_deref(),
    ));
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
            // ASCII blanks only: a last value ending in U+00A0 must keep it.
            String::from_utf8_lossy(&out.stdout)
                .trim_matches([' ', '\t', '\r', '\n'])
                .to_owned(),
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
        let (status, detail) = match first_command(&driver) {
            // It may well work: a warning, not a failure.
            FirstCommand::Unknown => (
                Status::Warn,
                format!("cannot tell which program merge.yonk.driver runs: {driver:?}"),
            ),
            _ => (
                Status::Fail,
                format!("merge.yonk.driver is empty or unparsable: {driver:?}"),
            ),
        };
        return (Check::bad(NAME, status, detail, SETUP_FIX), None);
    };
    // git runs the driver from the top of the work tree.
    let base = top.map(Path::to_path_buf).unwrap_or_else(|| git.cwd.into());
    let path = std::env::var_os("PATH");
    // A bare `yonk` must still be there after `npx` and friends have ended.
    let bare = !program.contains(['/', '\\']) && is_yonk_name(Path::new(&program));
    let search = if bare {
        lasting_path(path.clone())
    } else {
        path.clone()
    };
    let Some(bin) = resolve_program(&program, &base, search) else {
        if let Some(bin) = resolve_program(&program, &base, path).filter(|_| bare) {
            return (
                Check::bad(
                    NAME,
                    Status::Fail,
                    format!(
                        "merge.yonk.driver runs `{program}`, found only at {}, in a folder a runner adds for one command: git won't find it later",
                        bin.display()
                    ),
                    "install yonk (`npm install -g yonk-cli` or `cargo install yonk`)",
                ),
                None,
            );
        }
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

/// The program a driver command line runs, or `None` when that cannot be told
/// (see [`first_command`]).
pub(crate) fn driver_program(driver: &str) -> Option<String> {
    match first_command(driver) {
        FirstCommand::Program(p) => Some(p),
        FirstCommand::Unknown | FirstCommand::Broken => None,
    }
}

/// What `sh` runs first for a driver command line.
#[derive(Debug, PartialEq, Eq)]
enum FirstCommand {
    /// This program, quotes removed.
    Program(String),
    /// Something, but only the shell can tell what: an expansion, a builtin
    /// such as `exec`, a compound command...
    Unknown,
    /// Nothing: there is no program, or a quote is never closed.
    Broken,
}

/// Shell words that start a compound command instead of naming a program.
const SH_RESERVED: &[&str] = &[
    "!", "}", "case", "coproc", "do", "done", "elif", "else", "esac", "fi", "for", "function",
    "if", "select", "then", "time", "until", "while",
];

/// Builtins after which another command does the work, or none does.
const SH_BUILTINS: &[&str] = &[
    ".", ":", "alias", "bg", "break", "builtin", "cd", "command", "continue", "declare", "enable",
    "eval", "exec", "exit", "export", "fg", "getopts", "hash", "jobs", "let", "local", "popd",
    "pushd", "read", "readonly", "return", "set", "shift", "shopt", "source", "times", "trap",
    "type", "typeset", "ulimit", "umask", "unalias", "unset", "wait",
];

type Chars<'a> = std::iter::Peekable<std::str::Chars<'a>>;

/// Reads `driver` as git and then `sh` do, up to the first program. Anything
/// this reader does not model is `Unknown`, never a guess.
fn first_command(driver: &str) -> FirstCommand {
    let line = fill_placeholders(driver);
    let mut it = line.chars().peekable();
    let (mut assigned, mut path_set) = (false, false);
    loop {
        skip_blanks(&mut it, !assigned);
        let Some(&c) = it.peek() else {
            return FirstCommand::Broken;
        };
        if ends_word(c) || c == '#' || c == '~' {
            return FirstCommand::Unknown;
        }
        let word = match read_word(&mut it) {
            Ok(word) => word,
            Err(why) => return why,
        };
        if word.assigns {
            assigned = true;
            path_set |= word.text.starts_with("PATH=");
            continue;
        }
        let program = word.text;
        if program.is_empty() {
            return FirstCommand::Broken;
        }
        let bare = |words: &[&str]| !word.quoted && words.contains(&program.as_str());
        // `2>log yonk`: the digits belong to the redirection.
        let redirects = !word.quoted
            && program.chars().all(|c| c.is_ascii_digit())
            && matches!(it.peek(), Some('<' | '>'));
        let mut next = it.clone();
        skip_blanks(&mut next, false);
        if redirects
            || bare(SH_RESERVED)
            || SH_BUILTINS.contains(&program.as_str())
            // `yonk () ...` defines a function.
            || next.peek() == Some(&'(')
            // Looked up on a PATH that doctor does not have.
            || (path_set && !program.contains('/'))
        {
            return FirstCommand::Unknown;
        }
        return if quotes_close(it) {
            FirstCommand::Program(program)
        } else {
            FirstCommand::Broken
        };
    }
}

/// `driver` as git hands it to `sh`: `%%` is `%`, and `%O` and the like, whose
/// value is not known here, become NUL (which no git config value can hold).
fn fill_placeholders(driver: &str) -> String {
    let mut out = String::with_capacity(driver.len());
    let mut it = driver.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('%') => {
                it.next();
                out.push('%');
            }
            Some('O' | 'A' | 'B' | 'L' | 'P' | 'S' | 'X' | 'Y') => {
                it.next();
                out.push('\0');
            }
            _ => out.push('%'),
        }
    }
    out
}

/// Whether an unquoted `c` ends a word.
fn ends_word(c: char) -> bool {
    matches!(
        c,
        ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')'
    )
}

/// Skips spaces, tabs and backslash-newlines, and with `newlines` newlines.
fn skip_blanks(it: &mut Chars, newlines: bool) {
    loop {
        match it.peek() {
            Some(' ' | '\t') => {}
            Some('\n') if newlines => {}
            Some('\\') => {
                let mut ahead = it.clone();
                ahead.next();
                if ahead.peek() != Some(&'\n') {
                    return;
                }
                it.next();
            }
            _ => return,
        }
        it.next();
    }
}

/// One shell word, quotes removed.
struct Word {
    text: String,
    /// Some of it was quoted, so it is no reserved word.
    quoted: bool,
    /// It is a `NAME=value` assignment. Expansions stay in `text` unexpanded.
    assigns: bool,
}

/// Reads the word `it` is at; `Err` is what the whole command line then is.
fn read_word(it: &mut Chars) -> std::result::Result<Word, FirstCommand> {
    use FirstCommand::{Broken, Unknown};
    let mut w = Word {
        text: String::new(),
        quoted: false,
        assigns: false,
    };
    while let Some(c) = it.next_if(|c| !ends_word(*c)) {
        match c {
            '\'' => {
                w.quoted = true;
                loop {
                    match it.next().ok_or(Broken)? {
                        '\'' => break,
                        // git quotes a path it fills in, which ends this quote.
                        '\0' => return Err(Unknown),
                        c => w.text.push(c),
                    }
                }
            }
            '"' => {
                w.quoted = true;
                loop {
                    match it.next().ok_or(Broken)? {
                        '"' => break,
                        '\\' => match it.next().ok_or(Broken)? {
                            '\n' => {}
                            '\0' => return Err(Unknown),
                            c => {
                                if !matches!(c, '$' | '`' | '"' | '\\') {
                                    w.text.push('\\');
                                }
                                w.text.push(c);
                            }
                        },
                        c @ ('$' | '`') if !w.assigns || is_opaque(c, it) => return Err(Unknown),
                        '\0' if !w.assigns => return Err(Unknown),
                        c => w.text.push(c),
                    }
                }
            }
            '\\' => match it.next().ok_or(Unknown)? {
                '\n' => {}
                '\0' => return Err(Unknown),
                c => {
                    w.quoted = true;
                    w.text.push(c);
                }
            },
            '$' | '`' if !w.assigns || is_opaque(c, it) => return Err(Unknown),
            '\0' | '*' | '?' | '[' | '{' if !w.assigns => return Err(Unknown),
            '=' if !w.quoted && !w.assigns => {
                if w.text.strip_suffix('+').is_some_and(is_sh_name) {
                    return Err(Unknown);
                }
                w.assigns = is_sh_name(&w.text);
                w.text.push('=');
            }
            c => w.text.push(c),
        }
    }
    Ok(w)
}

/// Whether the `$` or backtick `c`, just read, starts something with quoting
/// rules of its own (`$(...)`, `${...}`, `$'...'`), unlike a plain `$NAME`.
fn is_opaque(c: char, it: &mut Chars) -> bool {
    c == '`' || (c == '$' && matches!(it.peek(), Some('(' | '{' | '[' | '\'' | '\\')))
}

fn is_sh_name(s: &str) -> bool {
    !s.starts_with(|c: char| c.is_ascii_digit())
        && !s.is_empty()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether every quote after the program is closed; `sh` runs nothing when one
/// is not. Gives the line the benefit of the doubt from the first construct
/// with quoting rules of its own (a comment, a here-document, an expansion).
fn quotes_close(mut it: Chars) -> bool {
    let mut word_start = false;
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                if !it.any(|c| c == '\'') {
                    return false;
                }
            }
            '"' => loop {
                match it.next() {
                    None => return false,
                    Some('"') => break,
                    Some('\\') => {
                        it.next();
                    }
                    Some(c) if is_opaque(c, &mut it) => return true,
                    Some(_) => {}
                }
            },
            '\\' => {
                if it.next() == Some('\n') {
                    continue;
                }
            }
            '#' if word_start => return true,
            '<' if it.peek() == Some(&'<') => return true,
            c if is_opaque(c, &mut it) => return true,
            _ => {}
        }
        word_start = ends_word(c);
    }
    true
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

/// Why git won't find `yonk` once this command has ended, or `None` when it
/// will. `yonk setup` and `yonk init` refuse on it: the merge driver they
/// register runs a bare `yonk`, and git's conflict without it has no markers,
/// so the other side's change is easily lost.
pub(crate) fn yonk_missing_later() -> Option<String> {
    let path = std::env::var_os("PATH");
    let base = Path::new(".");
    let found = resolve_program("yonk", base, lasting_path(path.clone()));
    if found.is_some_and(|bin| is_executable(&bin)) {
        return None;
    }
    let why = match resolve_program("yonk", base, path) {
        Some(bin) if bin.parent().is_some_and(is_runner_dir) => format!(
            "it is only at {}, in a folder a runner such as npx adds for one command",
            bin.display()
        ),
        _ => "it is not on your PATH".to_owned(),
    };
    Some(format!(
        "git won't find `yonk` later: {why}. Install it first (`npm install -g yonk-cli` \
         or `cargo install yonk`), then run this command again."
    ))
}

/// `path` without the folders that are only there for one command.
fn lasting_path(path: Option<OsString>) -> Option<OsString> {
    let dirs = std::env::split_paths(&path?)
        .filter(|d| !is_runner_dir(d))
        .collect::<Vec<_>>();
    std::env::join_paths(dirs).ok()
}

/// True for a `PATH` entry that a runner adds for one command: npx, `npm run`,
/// `npm exec`, `pnpm dlx` and `bunx` (any `node_modules/.bin`), `yarn dlx`,
/// `uvx` and `pipx run` (an environment in their cache).
fn is_runner_dir(dir: &Path) -> bool {
    let parts: Vec<String> = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    match parts.as_slice() {
        [.., "node_modules", ".bin"] => true,
        // Yarn's temporary folder of wrappers: `xfs-1a2b3c4d`.
        [.., last] if last.strip_prefix("xfs-").is_some_and(hex) => true,
        [head @ .., "bin" | "scripts"] => {
            // uv's cache: `uv/archive-v0/<id>/bin`.
            let uv = head.iter().any(|p| {
                ["archive-v", "environments-v", "builds-v"]
                    .iter()
                    .any(|k| p.strip_prefix(k).is_some_and(hex))
            });
            // pipx's cache: `pipx/.cache/<hash>/bin` and its other homes.
            let pipx = matches!(
                head,
                [.., "pipx", ".cache" | "cache", _] | [.., ".cache" | "caches", "pipx", _]
            ) || matches!(head, [.., ".cache", h] if h.len() == 15 && hex(h));
            uv || pipx
        }
        _ => false,
    }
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
            // Only what git splits attributes at: a value may hold U+00A0.
            let value = value.trim_matches([' ', '\t', '\r']);
            Some((path.to_owned(), value.to_owned()))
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

/// A merge driver and the patterns that name it.
type NamedDriver = (String, Vec<String>);

/// `check`, plus a warning for each merge driver the repo names and this clone
/// has not installed. An `ok` becomes a `warn`; a `fail` stays one.
fn with_missing_drivers(mut check: Check, top: Option<&Path>) -> Check {
    let Some(top) = top else {
        return check;
    };
    let missing = missing_drivers(&Git { cwd: top }, top);
    if missing.is_empty() {
        return check;
    }
    if check.status == Status::Ok {
        check.status = Status::Warn;
    }
    for (name, patterns) in &missing {
        let patterns: Vec<&str> = patterns.iter().map(String::as_str).collect();
        check.detail.push_str(&format!(
            "; .gitattributes names merge driver `{name}`, which this clone has not installed \
             (merge.{name}.driver is not set), for: {}",
            short_list(&patterns)
        ));
    }
    let keys: Vec<String> = missing
        .iter()
        .map(|(name, _)| format!("merge.{name}.driver"))
        .collect();
    let (drivers, are) = match keys.len() {
        1 => ("driver", "is"),
        _ => ("drivers", "are"),
    };
    let fix = format!(
        "install the repo's own merge {drivers} (its docs or setup script should say how) so that \
         {} {are} set; until then Yonk leaves these files to git",
        keys.join(", ")
    );
    check.fix = Some(match check.fix.take() {
        Some(first) => format!("{first}; {fix}"),
        None => fix,
    });
    check
}

/// The drivers the repo's attributes files name that have no command in the
/// git config. `merge.<name>.name` alone, or an empty command, is not one.
fn missing_drivers(git: &Git, top: &Path) -> Vec<NamedDriver> {
    const FILE: &str = ".gitattributes";
    let root = read_attributes(&top.join(FILE)).unwrap_or_default();
    let mut nested: Vec<(String, String)> = Vec::new();
    let args = ["ls-files", "-z", "--", ":(glob)**/.gitattributes"];
    if let Some((0, paths)) = git.run(&args) {
        for path in paths.split('\0').filter(|p| !p.is_empty() && *p != FILE) {
            if let Some(text) = read_attributes(&top.join(path)) {
                nested.push((path.to_owned(), text));
            }
        }
    }
    let mut named = named_drivers(&root, &nested);
    named.retain(|(name, _)| {
        match git.run(&["config", "--get", &format!("merge.{name}.driver")]) {
            Some((0, driver)) => driver.is_empty(),
            // 1: no such key. Anything else says nothing about the driver.
            other => matches!(other, Some((1, _))),
        }
    });
    named
}

/// The text of an attributes file as git reads it: not through a symlink, and
/// without a leading byte order mark. `None` when there is none to read.
fn read_attributes(path: &Path) -> Option<String> {
    // Only a regular file: opening a FIFO would hang.
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).into_owned();
    Some(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// The merge drivers that the root attributes file and the `nested` ones (path,
/// text) name, git's own and `yonk` left out, each with its patterns. Both in
/// the order first seen, without repeats (`yonk setup` repeats the repo's lines).
fn named_drivers(root: &str, nested: &[(String, String)]) -> Vec<NamedDriver> {
    let is_macro = |line: &&str| line.trim_start().starts_with("[attr]");
    // git honours macro definitions in the root file only.
    let macros: String = root
        .lines()
        .filter(is_macro)
        .flat_map(|line| [line, "\n"])
        .collect();
    let mut named: Vec<NamedDriver> = Vec::new();
    let mut add = |text: &str, file: Option<&str>| {
        let kept = crate::bench::attrs::MergeAttrs::parse(text).kept_lines();
        for line in kept.lines() {
            // From the right: a quoted pattern may hold spaces.
            let Some((pattern, setting)) = line.rsplit_once(' ') else {
                continue;
            };
            let Some(name) = setting.strip_prefix("merge=") else {
                continue;
            };
            // U+FFFD: not valid UTF-8, so the name cannot be looked up.
            if matches!(name, "" | "text" | "binary" | "union" | "yonk")
                || name.contains('\u{fffd}')
            {
                continue;
            }
            let pattern = match file {
                Some(file) => format!("{pattern} (in {file})"),
                None => pattern.to_owned(),
            };
            match named.iter_mut().find(|(n, _)| n == name) {
                Some((_, patterns)) if patterns.contains(&pattern) => {}
                Some((_, patterns)) => patterns.push(pattern),
                None => named.push((name.to_owned(), vec![pattern])),
            }
        }
    };
    add(root, None);
    for (file, text) in nested {
        let mut own = macros.clone();
        for line in text.lines().filter(|line| !is_macro(line)) {
            own.push_str(line);
            own.push('\n');
        }
        add(&own, Some(file));
    }
    named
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
    // Line by line: a CRLF checkout or a trimmed final newline changes nothing.
    if installed.lines().eq(expected.lines()) {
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
            (crate::setup::DRIVER_CMD, Some("yonk")),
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
    fn named_drivers_table() {
        type Case<'a> = (&'a str, &'a str, &'a str, &'a [(&'a str, &'a [&'a str])]);
        let in_block = crate::setup::install_block("codes.json merge=codes\n");
        // (name, root file, sub/.gitattributes, drivers with their patterns)
        let cases: &[Case] = &[
            (
                "plain",
                "codes.json merge=codes\n",
                "",
                &[("codes", &["codes.json"])],
            ),
            (
                "built-ins and yonk",
                "a merge=text\nb merge=binary\nc merge=union\nd merge=yonk\ne merge\nf merge=\n",
                "",
                &[],
            ),
            ("no merge", "a -merge\nb binary\nc !merge\n", "", &[]),
            ("comment", "# a merge=codes\n", "", &[]),
            (
                "names are case-sensitive",
                "a merge=Text\n",
                "",
                &[("Text", &["a"])],
            ),
            (
                "root macro, used in the root and nested",
                "[attr]gen merge=codes\na gen\n",
                "b gen\n",
                &[("codes", &["a", "b (in sub/.gitattributes)"])],
            ),
            (
                "git ignores a nested macro",
                "",
                "[attr]gen merge=codes\nb gen\n",
                &[],
            ),
            (
                "quoted pattern with a space",
                "\"my codes.json\" merge=codes\n",
                "",
                &[("codes", &["\"my codes.json\""])],
            ),
            (
                "crlf",
                "codes.json merge=codes\r\n",
                "",
                &[("codes", &["codes.json"])],
            ),
            (
                "repeated in the yonk block",
                &in_block,
                "",
                &[("codes", &["codes.json"])],
            ),
            (
                "handed back to git later",
                "codes.json merge=codes\ncodes.json merge=text\n",
                "",
                &[],
            ),
            (
                "two drivers",
                "a merge=one\nb merge=two\nc merge=one\n",
                "",
                &[("one", &["a", "c"]), ("two", &["b"])],
            ),
            ("not utf-8", "a merge=c\u{fffd}\n", "", &[]),
        ];
        for (case, root, sub, want) in cases {
            let nested = [("sub/.gitattributes".to_owned(), (*sub).to_owned())];
            let got = named_drivers(root, &nested);
            let got: Vec<(&str, Vec<&str>)> = got
                .iter()
                .map(|(n, p)| (n.as_str(), p.iter().map(String::as_str).collect()))
                .collect();
            let want: Vec<(&str, Vec<&str>)> = want.iter().map(|(n, p)| (*n, p.to_vec())).collect();
            assert_eq!(got, want, "{case}");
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
    pub(super) struct Scripts(pub(super) PathBuf);

    #[cfg(unix)]
    impl Scripts {
        pub(super) fn new(tag: &str) -> Scripts {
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

/// Properties of the three parsers doctor rests on: the driver command line,
/// the attributes block and `git check-attr` output.
#[cfg(test)]
mod prop_tests {
    use super::*;
    use crate::setup::{block, install_block, split_block, BLOCK_END, BLOCK_START};
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

    /// At least 256 cases; `PROPTEST_CASES` asks for more.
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

    // --- driver command lines ---

    #[derive(Clone, Copy, Debug)]
    enum Quote {
        Single,
        Double,
        Backslash,
        /// Unquoted when that is safe, else single quotes.
        Bare,
    }

    fn quote(text: &str, how: Quote) -> String {
        match how {
            Quote::Double => {
                let mut s = String::from("\"");
                for c in text.chars() {
                    if matches!(c, '$' | '`' | '"' | '\\') {
                        s.push('\\');
                    }
                    s.push(c);
                }
                s + "\""
            }
            Quote::Backslash => text.chars().flat_map(|c| ['\\', c]).collect(),
            Quote::Bare
                if text
                    .chars()
                    .all(|c| c.is_alphanumeric() || "/%".contains(c)) =>
            {
                text.to_owned()
            }
            Quote::Single | Quote::Bare => format!("'{}'", text.replace('\'', "'\\''")),
        }
    }

    fn quotes() -> impl Strategy<Value = Quote> + Clone {
        select(vec![
            Quote::Single,
            Quote::Double,
            Quote::Backslash,
            Quote::Bare,
        ])
    }

    /// A driver command line and the program it runs, known from how the line
    /// was put together (`None`: not to be told, or none).
    fn command() -> impl Strategy<Value = (String, Option<String>)> {
        let chunk = select(vec![
            "/opt", "a b", "it's", "$HOME", "\"", "\\", "é", "100%", "*", "yonk",
        ]);
        let program = (prop::collection::vec((chunk, quotes()), 1..=5), quotes()).prop_map(
            |(mut chunks, last)| {
                // A path, so never a builtin or a reserved word.
                chunks.push(("/yonk", last));
                let name: String = chunks.iter().map(|(text, _)| *text).collect();
                let line: String = chunks.iter().map(|(text, how)| quote(text, *how)).collect();
                (line.replace('%', "%%"), name)
            },
        );
        let value = prop_oneof![
            (select(vec!["", "1", "a b", "it's", "100%"]), quotes())
                .prop_map(|(v, how)| quote(v, how).replace('%', "%%")),
            select(vec!["$X", "\"$X y\"", "x=y", "~/*"]).prop_map(str::to_owned),
        ];
        let assignments = prop::collection::vec((select(vec!["A", "B_1", "_c"]), value), 0..=2)
            .prop_map(|v| -> String { v.iter().map(|(n, v)| format!("{n}={v} ")).collect() });
        let start = (select(vec!["", "  ", "\t", "\n ", "\\\n"]), assignments)
            .prop_map(|(blank, assignments)| format!("{blank}{assignments}"));
        let args = select(vec![
            "",
            " merge %O %A \"%P\"",
            "\tmerge --marker-size %L %O %A %B %P",
            " 'a b' \"c\\\"d\" it\\'s",
            " merge 2>/dev/null",
            ">log; echo done",
            " merge # it's",
            "\\\n merge",
        ]);
        let told = (start.clone(), program.clone(), args)
            .prop_map(|(start, (line, name), args)| (format!("{start}{line}{args}"), Some(name)));
        let untold = (
            start,
            prop_oneof![
                select(vec![
                    "$HOME/yonk merge",
                    "\"$HOME/yonk\" merge",
                    "~/yonk merge",
                    "\"\" merge",
                    "",
                    "exec yonk merge",
                    "%P merge",
                ])
                .prop_map(str::to_owned),
                (program, select(vec![" \"merge", " 'merge", "'", "\""]))
                    .prop_map(|((line, _), open)| format!("{line}{open}")),
            ],
        )
            .prop_map(|(start, rest)| (format!("{start}{rest}"), None));
        prop_oneof![3 => told, 1 => untold]
    }

    // --- attributes files ---

    /// The repository's own lines around the block, and how the file is saved.
    #[derive(Clone, Debug)]
    struct Attrs {
        before: String,
        after: String,
        crlf: bool,
        final_newline: bool,
    }

    impl Attrs {
        fn save(&self, text: &str) -> String {
            save(text, self.crlf, self.final_newline)
        }
    }

    fn save(text: &str, crlf: bool, final_newline: bool) -> String {
        let mut text = text.to_owned();
        if !final_newline && text.ends_with('\n') {
            text.pop();
        }
        if crlf {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        text
    }

    /// One line; `n` makes its pattern unique.
    fn attr_line(kind: u8, n: usize) -> String {
        match kind {
            0 => format!("*.x{n} merge=union\n"),
            1 => format!("*.x{n} -merge\n"),
            2 => format!("*.x{n} merge=text\n"),
            3 => format!("*.x{n} binary\n"),
            4 => format!("# note {n}\n"),
            5 => "\n".to_owned(),
            _ => format!("é*.x{n} merge=union\n"),
        }
    }

    fn attrs() -> impl Strategy<Value = Attrs> {
        let kinds = || prop::collection::vec(0u8..7, 0..6);
        (kinds(), kinds(), any::<bool>(), any::<bool>()).prop_map(
            |(before, after, crlf, final_newline)| {
                let split = before.len();
                let mut lines = before.into_iter().chain(after).enumerate();
                let mut take = |n: usize| -> String {
                    lines
                        .by_ref()
                        .take(n)
                        .map(|(n, k)| attr_line(k, n))
                        .collect()
                };
                Attrs {
                    before: take(split),
                    after: take(usize::MAX),
                    crlf,
                    final_newline,
                }
            },
        )
    }

    /// One change to the lines between the markers.
    #[derive(Clone, Debug)]
    enum Edit {
        Delete(Index),
        Alter(Index, bool),
        Duplicate(Index),
        Insert(Index),
        Swap(Index, Index),
        /// A block of a yonk with fewer packs: every n-th routing line only.
        Older(usize),
    }

    const EDITS: [&str; 6] = ["delete", "alter", "duplicate", "insert", "swap", "older"];

    impl Edit {
        fn kind(&self) -> usize {
            match self {
                Edit::Delete(_) => 0,
                Edit::Alter(..) => 1,
                Edit::Duplicate(_) => 2,
                Edit::Insert(_) => 3,
                Edit::Swap(..) => 4,
                Edit::Older(_) => 5,
            }
        }

        /// Edits `body` and returns the line it deleted, if just one.
        fn apply(&self, body: &mut Vec<String>) -> Option<String> {
            let len = body.len();
            match self {
                Edit::Delete(at) => return Some(body.remove(at.index(len))),
                Edit::Alter(at, front) => {
                    body[at.index(len)].insert_str(0, if *front { " " } else { "x" });
                }
                Edit::Duplicate(at) => {
                    let at = at.index(len);
                    body.insert(at, body[at].clone());
                }
                Edit::Insert(at) => body.insert(at.index(len + 1), "*.zz merge=yonk".to_owned()),
                Edit::Swap(a, b) => {
                    let a = a.index(len);
                    let b = (a + 1 + b.index(len - 1)) % len;
                    assert_ne!(body[a], body[b], "setup writes no line twice");
                    body.swap(a, b);
                }
                Edit::Older(nth) => {
                    let mut n = 0;
                    body.retain(|l| {
                        n += 1;
                        !l.ends_with("merge=yonk") || n % nth == 0
                    });
                    assert!(len - body.len() > 1, "several lines dropped");
                }
            }
            None
        }
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let at = any::<Index>;
        prop_oneof![
            at().prop_map(Edit::Delete),
            (at(), any::<bool>()).prop_map(|(i, front)| Edit::Alter(i, front)),
            at().prop_map(Edit::Duplicate),
            at().prop_map(Edit::Insert),
            (at(), at()).prop_map(|(a, b)| Edit::Swap(a, b)),
            (2usize..5).prop_map(Edit::Older),
        ]
    }

    // --- check-attr output ---

    /// `Ok((path, value))` is a row, `Err` a line of noise.
    type Row = std::result::Result<(String, String), &'static str>;

    fn rows() -> impl Strategy<Value = Vec<Row>> {
        let char_but = |not: fn(char) -> bool| {
            any::<char>().prop_filter_map("not in this field", move |c| {
                (!not(c)).then(|| c.to_string())
            })
        };
        let path = prop::collection::vec(
            prop_oneof![
                3 => select(vec![
                    "a.ts", "sub dir/b.py", ": merge: ", ": merge:", "é", " ", "\"\\303\\251.ts\"",
                ])
                .prop_map(str::to_owned),
                1 => char_but(char::is_control),
            ],
            1..4,
        )
        .prop_map(|v| v.concat());
        let value = prop_oneof![
            select(vec![
                "yonk",
                "unspecified",
                "unset",
                "\u{a0}yonk\u{a0}",
                "\u{a0}"
            ])
            .prop_map(str::to_owned),
            prop::collection::vec(char_but(|c| matches!(c, ' ' | '\t' | '\r' | '\n')), 1..5)
                .prop_map(|v| v.concat()),
        ];
        let noise = select(vec![
            "noise",
            "",
            "a: merge:",
            "warning: é",
            "a: diff: yonk",
        ]);
        prop::collection::vec(
            prop_oneof![4 => (path, value).prop_map(Ok), 1 => noise.prop_map(Err)],
            0..8,
        )
    }

    fn check_attr_output(rows: &[Row], eol: &str) -> String {
        rows.iter()
            .map(|r| match r {
                Ok((path, value)) => format!("{path}: merge: {value}{eol}"),
                Err(noise) => format!("{noise}{eol}"),
            })
            .collect()
    }

    // --- garbage ---

    /// Token soup, soup in and around a block, and valid inputs cut at any
    /// character.
    fn garbage() -> impl Strategy<Value = String> {
        let token = prop_oneof![
            3 => select(vec![
                BLOCK_START, BLOCK_END, "# >>> yonk\n", "# <<< yonk\n", "'", "\"", "\\", "%", "%P",
                "$", "`", "=", "\0", "\n", "\r", "\r\n", " ", ": merge: ", "*.x1", " -merge\n",
                " merge=union", "[attr]", "yonk", "#",
            ])
            .prop_map(str::to_owned),
            1 => any::<char>().prop_map(String::from),
        ];
        let valid = prop_oneof![
            command().prop_map(|(line, _)| line),
            attrs().prop_map(|a| a.save(&(install_block(&a.before) + &a.after))),
            rows().prop_map(|r| check_attr_output(&r, "\n")),
        ];
        let cut = (valid, any::<Index>()).prop_map(|(mut text, at)| {
            let mut end = at.index(text.len() + 1);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text
        });
        let soup = prop::collection::vec(token, 0..16).prop_map(|v| v.concat());
        let blocks = prop::collection::vec(soup.clone(), 3)
            .prop_map(|v| format!("{}\n{BLOCK_START}\n{}\n{BLOCK_END}\n{}", v[0], v[1], v[2]));
        prop_oneof![2 => soup, 1 => blocks, 2 => cut]
    }

    const FILE: &str = "dir/.gitattributes";

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn finds_the_program((line, program) in command()) {
            prop_assert_eq!(driver_program(&line), program);
        }

        #[test]
        fn fresh_block_is_silent(a in attrs(), g in garbage(), tail in garbage()) {
            for (own, tail) in [(&a.before, &a.after), (&a.before, &tail), (&g, &a.after), (&g, &tail)] {
                let whole = install_block(own);
                for text in [whole.clone() + tail, whole] {
                    for (crlf, newline) in [(false, true), (false, false), (true, true), (true, false)] {
                        let text = save(&text, crlf, newline);
                        prop_assert_eq!(stale_block(FILE, "", &text), None, "{:?}", text);
                    }
                }
            }
        }

        #[test]
        fn fresh_block_under_inherited_lines_is_silent(
            root in attrs(),
            g in garbage(),
            a in attrs(),
        ) {
            for inherited in [root.save(&root.before), root.save(&install_block(&root.before)), g] {
                let mut above = inherited.clone();
                if !above.is_empty() && !above.ends_with('\n') {
                    above.push('\n');
                }
                let own = block(&format!("{above}{}", a.before));
                let text = a.save(&format!("{}{own}{}", a.before, a.after));
                prop_assert_eq!(stale_block(FILE, &inherited, &text), None, "{:?} {:?}", inherited, text);
            }
        }

        #[test]
        fn changed_block_speaks(a in attrs(), edit in edit()) {
            let fresh = install_block(&a.before);
            let mut body: Vec<String> = fresh[a.before.len()..].lines().map(str::to_owned).collect();
            prop_assert_eq!(body.pop(), Some(BLOCK_END.to_owned()));
            prop_assert_eq!(body.remove(0), BLOCK_START);
            let deleted = edit.apply(&mut body);
            let text = a.save(&format!(
                "{}{BLOCK_START}\n{}\n{BLOCK_END}\n{}", a.before, body.join("\n"), a.after
            ));
            let detail = stale_block(FILE, "", &text);
            prop_assert!(detail.is_some(), "{text:?}");
            let detail = detail.unwrap_or_default();
            prop_assert!(detail.contains(FILE), "{detail}");
            if let Some(line) = deleted.filter(|l| !l.starts_with('#')) {
                prop_assert!(detail.contains(&line), "{detail} lacks {line}");
            }
        }

        #[test]
        fn changed_lines_above_speak(a in attrs()) {
            const RULE: &str = "*.unique merge=union";
            let above = format!("{RULE}\n{}", a.before);
            for (now, then, says) in [
                (&above, &a.before, "does not repeat"),
                (&a.before, &above, "still has"),
            ] {
                let text = a.save(&format!("{now}{}{}", block(then), a.after));
                let detail = stale_block(FILE, "", &text).unwrap_or_default();
                for needle in [FILE, says, RULE] {
                    prop_assert!(detail.contains(needle), "{detail:?} lacks {needle}");
                }
            }
        }

        /// A block that lost a marker is no block: `git check-attr` tells
        /// doctor which files its lines still route.
        #[test]
        fn block_without_a_marker_is_silent(a in attrs(), start in any::<bool>(), g in garbage()) {
            let marker = if start { BLOCK_START } else { BLOCK_END };
            let cut = (install_block(&a.before) + &a.after).replacen(&format!("{marker}\n"), "", 1);
            let cut = a.save(&cut);
            prop_assert!(split_block(&cut).is_none());
            prop_assert_eq!(stale_block(FILE, "", &cut), None);
            prop_assert!(split_block(&g).is_some() || stale_block(FILE, "", &g).is_none());
        }

        #[test]
        fn check_attr_gives_every_row_back(rows in rows()) {
            let want: Vec<_> = rows.iter().filter_map(|r| r.clone().ok()).collect();
            for eol in ["\n", "\r\n"] {
                prop_assert_eq!(&parse_check_attr(&check_attr_output(&rows, eol)), &want);
            }
        }

        #[test]
        fn never_panics(g in garbage(), inherited in garbage()) {
            driver_program(&g);
            stale_block(FILE, "", &g);
            stale_block(FILE, &inherited, &g);
            stale_block(FILE, &g, &install_block(&inherited));
            parse_check_attr(&g);
        }
    }

    /// The properties above must not hold only because the generators miss
    /// the interesting shapes.
    #[test]
    fn generator_reaches_the_code() {
        const NAMES: [&str; 14] = [
            "quoted program",
            "backslash",
            "mixed quoting",
            "assignment",
            "%%",
            "no program to tell",
            "fresh block with kept lines",
            "changed block found",
            "CRLF",
            "no final newline",
            "inherited kept line repeated",
            "path containing `: merge: `",
            "value with U+00A0",
            "garbage with a complete block",
        ];
        let counts: [Cell<u32>; NAMES.len()] = Default::default();
        let edits: [Cell<u32>; EDITS.len()] = Default::default();
        let bump = |c: &Cell<u32>, yes: bool| c.set(c.get() + u32::from(yes));
        TestRunner::new(config())
            .run(
                &(command(), attrs(), attrs(), edit(), rows(), garbage()),
                |((line, program), a, root, edit, rows, g)| {
                    let told = program.is_some();
                    let fresh = install_block(&a.before);
                    let kept = |above: &str, own: &str| {
                        above
                            .lines()
                            .any(|l| l.ends_with("merge=union") && own.lines().any(|o| o == l))
                    };
                    let row = |f: fn(&(String, String)) -> bool| rows.iter().flatten().any(f);
                    let seen = [
                        told && line.contains(['\'', '"']),
                        told && line.contains('\\'),
                        told && line.contains('\'') && line.contains('"'),
                        told && ["A=", "B_1=", "_c="].iter().any(|n| {
                            line.trim_start_matches(['\\', '\n', ' ', '\t'])
                                .starts_with(n)
                        }),
                        told && line.contains("%%"),
                        !told,
                        kept(&a.before, &fresh[a.before.len()..]),
                        split_block(&fresh).is_some(),
                        a.crlf,
                        !a.final_newline,
                        kept(
                            &root.before,
                            &block(&format!("{}{}", root.before, a.before)),
                        ),
                        row(|(path, _)| path.contains(": merge: ")),
                        row(|(_, value)| value.contains('\u{a0}')),
                        split_block(&g).is_some(),
                    ];
                    for (c, yes) in counts.iter().zip(seen) {
                        bump(c, yes);
                    }
                    bump(&edits[edit.kind()], true);
                    Ok(())
                },
            )
            .unwrap();
        for (name, n) in NAMES.iter().zip(&counts).chain(EDITS.iter().zip(&edits)) {
            assert!(n.get() >= 10, "{name}: {}", n.get());
        }
    }

    /// Shapes the parsers once got wrong, and the edges of what they model.
    #[test]
    fn regression_table() {
        use FirstCommand::{Broken, Unknown};
        let runs = |p: &str| FirstCommand::Program(p.to_owned());
        let cases = [
            // Quoting.
            ("/opt/a\\ b/yonk merge", runs("/opt/a b/yonk")),
            ("'/a b'/yonk merge", runs("/a b/yonk")),
            ("/a\" \"b/'yonk' merge", runs("/a b/yonk")),
            ("'it'\\''s/yonk'", runs("it's/yonk")),
            (r#""a\"b\\c\d\$e/yonk""#, runs(r#"a"b\c\d$e/yonk"#)),
            ("\"a\\\nb\" x", runs("ab")),
            ("yo\\\nnk merge", runs("yonk")),
            ("'a\\\nb' x", runs("a\\\nb")),
            ("\n\n yonk merge", runs("yonk")),
            ("yonk\u{a0}x\r merge", runs("yonk\u{a0}x\r")),
            ("yonk\\", Unknown),
            // Placeholders.
            ("/100%%/yonk %O", runs("/100%/yonk")),
            ("/100%/yonk %O", runs("/100%/yonk")),
            ("%%O/yonk", runs("%O/yonk")),
            ("%P/yonk", Unknown),
            ("'%A' merge", Unknown),
            // Assignments.
            ("A=1 yonk merge", runs("yonk")),
            ("A='x y' B=\"$X z\" C=$X yonk", runs("yonk")),
            ("PATH=/x /opt/yonk", runs("/opt/yonk")),
            ("PATH=/x yonk", Unknown),
            ("A=$(x) yonk", Unknown),
            ("A=${X:-a b} yonk", Unknown),
            ("A=`x y` yonk", Unknown),
            ("A+=1 yonk", Unknown),
            ("A=1\nyonk", Unknown),
            ("A=1; yonk", Unknown),
            ("A='%P' yonk", Unknown),
            ("'A'=1 yonk", runs("A=1")),
            ("A\\=1 yonk", runs("A=1")),
            ("1A=1 yonk", runs("1A=1")),
            ("A=1", Broken),
            // Expansions and globs.
            ("$HOME/yonk merge", Unknown),
            ("\"$HOME/yonk\" merge", Unknown),
            ("'$HOME/yonk' merge", runs("$HOME/yonk")),
            ("`which yonk` merge", Unknown),
            ("~/yonk merge", Unknown),
            ("'~/yonk' merge", runs("~/yonk")),
            ("/opt/*/yonk merge", Unknown),
            ("/opt/{a,b}/yonk merge", Unknown),
            // Shell syntax.
            ("# yonk", Unknown),
            ("(yonk merge)", Unknown),
            ("{ yonk merge; }", Unknown),
            (">log yonk merge", Unknown),
            ("2>log yonk merge", Unknown),
            ("yonk() { :; }", Unknown),
            ("yonk () { :; }", Unknown),
            ("if true; then yonk; fi", Unknown),
            ("! yonk merge", Unknown),
            ("'if' x", runs("if")),
            ("exec yonk merge", Unknown),
            ("'exec' yonk merge", Unknown),
            ("cd /x && yonk merge", Unknown),
            ("env A=1 yonk merge", runs("env")),
            ("yonk;x", runs("yonk")),
            ("yonk>log", runs("yonk")),
            ("yonk|x", runs("yonk")),
            ("yonk\nx", runs("yonk")),
            // Quotes after the program.
            ("yonk \"merge", Broken),
            ("yonk 'merge", Broken),
            ("yonk \"a\\\"", Broken),
            ("yonk it\\'s", runs("yonk")),
            ("yonk a#'b", Broken),
            ("yonk # it's", runs("yonk")),
            ("yonk \"$(echo \"a\")\"", runs("yonk")),
            ("yonk <<E\nit's\nE", runs("yonk")),
        ];
        for (line, want) in cases {
            assert_eq!(first_command(line), want, "for {line:?}");
        }

        for text in [install_block(""), install_block("*.x1 merge=union\n")] {
            for (crlf, newline) in [(true, true), (true, false), (false, false)] {
                let text = save(&text, crlf, newline);
                assert_eq!(stale_block(FILE, "", &text), None, "for {text:?}");
            }
        }

        assert_eq!(
            parse_check_attr("a: merge: \u{a0}yonk\u{a0}\r\n"),
            [("a".to_owned(), "\u{a0}yonk\u{a0}".to_owned())]
        );
    }

    /// The model of `sh` against the real one, on fixed lines only: nothing
    /// generated is ever run.
    #[cfg(unix)]
    #[test]
    fn matches_real_sh() {
        let dir = super::tests::Scripts::new("a b'c");
        // A link, not a script: running a file just written can fail (ETXTBSY).
        let sh = dir.0.join("sh");
        std::os::unix::fs::symlink("/bin/sh", &sh).unwrap();
        let path = sh.to_str().unwrap();
        let (head, tail) = path.split_at(path.find(' ').unwrap());
        let single = quote(path, Quote::Single);
        for program in [
            single.clone(),
            quote(path, Quote::Double),
            quote(path, Quote::Backslash),
            quote(head, Quote::Double) + &quote(tail, Quote::Single),
            quote(head, Quote::Single) + "\\\n" + &quote(tail, Quote::Backslash),
            format!("\n A='x y' B=\"$HOME z\" {single}"),
        ] {
            let line = format!("{program} -c 'echo ran'");
            let out = Command::new("sh").args(["-c", &line]).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n", "{line}");
            let driver = line.replace('%', "%%");
            assert_eq!(driver_program(&driver).as_deref(), Some(path), "{line}");
        }
    }

    /// A line doctor cannot read may work, so it warns; one `sh` cannot read
    /// never does, so it fails.
    #[cfg(unix)]
    #[test]
    fn check_driver_warns_when_it_cannot_tell() {
        let dir = super::tests::Scripts::new("cannot-tell");
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(&dir.0)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q"]);
        for (driver, status, says) in [
            (
                "~/bin/yonk merge",
                Status::Warn,
                "cannot tell which program",
            ),
            ("\"open", Status::Fail, "empty or unparsable"),
        ] {
            git(&["config", "merge.yonk.driver", driver]);
            let (check, bin) = check_driver(&Git { cwd: &dir.0 }, None);
            assert_eq!((check.status, bin), (status, None), "{driver}");
            assert!(check.detail.contains(says), "{}", check.detail);
            assert_eq!(check.fix.as_deref(), Some(SETUP_FIX), "{driver}");
        }
    }
}
