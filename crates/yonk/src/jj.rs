//! `yonk setup --jj`: register yonk as a Jujutsu (jj) merge tool.
//!
//! Writes [`JJ_SNIPPET`] (the `[merge-tools.yonk]` table) into jj's repo
//! config, or with `--global` into the user config, inside a marked
//! `# >>> yonk` / `# <<< yonk` block so reruns replace it in place and
//! `--uninstall` removes exactly what yonk wrote. `yonk merge --output` already
//! accepts jj's `$base $left $right $output` order, so no wrapper is needed.
//!
//! The config path comes from `jj config path --user|--repo` when jj is
//! installed, so it matches whatever jj itself reads; otherwise yonk falls
//! back to jj's documented defaults (`$JJ_CONFIG`, `$XDG_CONFIG_HOME/jj/config.toml`,
//! `~/.config/jj/config.toml`, and `.jj/repo/config.toml` for a repo).

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{bail, Context, Result};

use crate::setup::{BLOCK_END, BLOCK_START, JJ_SNIPPET};

/// Written before the block when yonk had to end the file's last line first, so
/// that [`remove_block`] can take that newline away again.
const NO_NEWLINE_NOTE: &str = "# (yonk: this file had no final newline)\n";

/// What `yonk setup --jj` should do.
#[derive(Debug, Default, Clone, Copy)]
pub struct JjArgs {
    /// Write the user config instead of the current repo's.
    pub global: bool,
    pub uninstall: bool,
    pub dry_run: bool,
}

/// Where jj runs and which environment it sees. Tests pass a temp directory,
/// fake `HOME`/`XDG_CONFIG_HOME`, and `jj: None` so no real jj is invoked.
pub struct JjEnv {
    pub cwd: PathBuf,
    pub vars: Vec<(OsString, OsString)>,
    /// The jj program to ask for config paths; `None` uses the fallbacks only.
    pub jj: Option<OsString>,
}

impl JjEnv {
    /// The real environment: current directory, process env, `jj` on PATH.
    pub fn from_process() -> Result<JjEnv> {
        Ok(JjEnv {
            cwd: std::env::current_dir().context("reading the current directory")?,
            vars: Vec::new(),
            jj: Some("jj".into()),
        })
    }

    fn var(&self, key: &str) -> Option<OsString> {
        self.vars
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os(key))
            .filter(|v| !v.is_empty())
    }

    /// `jj config path <scope>`: every path jj prints, in order. With a
    /// `timeout`, jj is killed when it overruns; without one it is waited for.
    fn jj_config_paths(&self, scope: &str, timeout: Option<Duration>) -> JjAnswer {
        let Some(jj) = self.jj.as_ref() else {
            return JjAnswer::NoAnswer;
        };
        let mut cmd = Command::new(jj);
        cmd.args(["config", "path", scope])
            .current_dir(&self.cwd)
            .envs(self.vars.iter().map(|(k, v)| (k, v)));
        let stdout = match timeout {
            None => match cmd.stdin(Stdio::null()).stderr(Stdio::null()).output() {
                Ok(out) if out.status.success() => out.stdout,
                _ => return JjAnswer::NoAnswer,
            },
            Some(t) => match crate::doctor::run_bounded(&mut cmd, t) {
                crate::doctor::Bounded::Exited {
                    success: true,
                    stdout,
                } => stdout,
                crate::doctor::Bounded::TimedOut => return JjAnswer::TimedOut,
                _ => return JjAnswer::NoAnswer,
            },
        };
        let text = String::from_utf8_lossy(&stdout);
        let paths: Vec<PathBuf> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(PathBuf::from)
            .collect();
        if paths.is_empty() {
            JjAnswer::NoAnswer
        } else {
            JjAnswer::Paths(paths)
        }
    }

    /// `jj config path <scope>`; `None` if jj is missing or fails.
    fn jj_config_path(&self, scope: &str) -> Option<PathBuf> {
        // Several user config files are possible (`JJ_CONFIG=a:b`); later
        // ones override earlier ones, so the last is where ours takes effect.
        match self.jj_config_paths(scope, None) {
            JjAnswer::Paths(mut p) => p.pop(),
            _ => None,
        }
    }
}

/// What `jj config path` gave.
enum JjAnswer {
    Paths(Vec<PathBuf>),
    /// jj is missing, failed, or printed nothing.
    NoAnswer,
    /// jj overran its timeout and was killed.
    TimedOut,
}

/// The jj config files doctor should read.
pub(crate) struct JjConfigFiles {
    pub files: Vec<PathBuf>,
    /// `jj config path` hung, so some files are jj's defaults instead.
    pub jj_timed_out: bool,
}

/// Every jj config file that could hold yonk's `[merge-tools.yonk]` table,
/// for `yonk doctor`: the repo config, then the user configs. Each scope is
/// resolved the way `yonk setup --jj` resolves it: `jj config path` when jj
/// answers, else jj's documented defaults. Each jj call is bounded by
/// `timeout`; a scope that times out uses its defaults, and after a `--repo`
/// timeout jj is not asked again for `--user` (doctor waits about one
/// timeout, not two). A directory entry (allowed in `$JJ_CONFIG`) expands to
/// the `*.toml` files in it, which jj loads in name order. Never errors: a
/// scope that cannot be resolved adds nothing.
pub(crate) fn config_files(env: &JjEnv, timeout: Duration) -> JjConfigFiles {
    let mut out = Vec::new();
    let mut jj_timed_out = false;
    match env.jj_config_paths("--repo", Some(timeout)) {
        JjAnswer::Paths(paths) => out.extend(paths),
        JjAnswer::NoAnswer => out.extend(repo_config_fallback(&env.cwd).ok()),
        JjAnswer::TimedOut => {
            jj_timed_out = true;
            out.extend(repo_config_fallback(&env.cwd).ok());
        }
    }
    let user = if jj_timed_out {
        JjAnswer::NoAnswer
    } else {
        env.jj_config_paths("--user", Some(timeout))
    };
    match user {
        JjAnswer::Paths(paths) => out.extend(paths),
        JjAnswer::NoAnswer => out.extend(user_config_fallbacks(env)),
        JjAnswer::TimedOut => {
            jj_timed_out = true;
            out.extend(user_config_fallbacks(env));
        }
    }
    let mut files = Vec::with_capacity(out.len());
    for p in out {
        if p.is_dir() {
            let mut tomls: Vec<PathBuf> = std::fs::read_dir(&p)
                .into_iter()
                .flatten()
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| f.extension().is_some_and(|x| x == "toml") && f.is_file())
                .collect();
            tomls.sort();
            files.extend(tomls);
        } else {
            files.push(p);
        }
    }
    JjConfigFiles {
        files,
        jj_timed_out,
    }
}

/// jj's user config candidates when jj cannot be asked: every `$JJ_CONFIG`
/// entry, else the XDG / HOME defaults (`~/.jjconfig.toml` included).
fn user_config_fallbacks(env: &JjEnv) -> Vec<PathBuf> {
    if let Some(cfg) = env.var("JJ_CONFIG") {
        return std::env::split_paths(&cfg)
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
    }
    let mut out = Vec::new();
    if let Some(xdg) = env.var("XDG_CONFIG_HOME") {
        out.push(Path::new(&xdg).join("jj").join("config.toml"));
    }
    if let Some(home) = env.var("HOME").or_else(|| env.var("USERPROFILE")) {
        let home = Path::new(&home);
        out.push(home.join(".config").join("jj").join("config.toml"));
        out.push(home.join(".jjconfig.toml"));
    }
    out
}

/// Runs `yonk setup --jj` against the real environment.
pub fn run(args: JjArgs, out: &mut dyn Write) -> Result<()> {
    execute(&args, &JjEnv::from_process()?, out)
}

pub fn execute(args: &JjArgs, env: &JjEnv, out: &mut dyn Write) -> Result<()> {
    let path = if args.global {
        user_config_path(env)?
    } else {
        repo_config_path(env)?
    };
    let scope = if args.global { "user" } else { "repo" };
    let prefix = if args.dry_run { "would " } else { "" };

    let existing = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let updated = if args.uninstall {
        remove_block(&existing)
    } else {
        install_block(&existing)
    }
    .with_context(|| format!("updating {}", path.display()))?;

    if updated == existing {
        writeln!(out, "{} already up to date", path.display())?;
    } else {
        let verb = if args.uninstall {
            "remove merge-tools.yonk from"
        } else {
            "write merge-tools.yonk to"
        };
        writeln!(
            out,
            "{prefix}{verb} the jj {scope} config {}",
            path.display()
        )?;
        if args.dry_run {
            if !args.uninstall {
                writeln!(out, "{}", block().trim_end())?;
            }
        } else {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            std::fs::write(&path, &updated)
                .with_context(|| format!("writing {}", path.display()))?;
        }
    }
    if !args.uninstall {
        writeln!(
            out,
            "Resolve conflicts with `jj resolve --tool yonk` (see docs/jj.md)."
        )?;
    }
    Ok(())
}

/// jj's user config file.
fn user_config_path(env: &JjEnv) -> Result<PathBuf> {
    if let Some(p) = env.jj_config_path("--user") {
        return Ok(p);
    }
    if let Some(cfg) = env.var("JJ_CONFIG") {
        // Mirror `jj config path --user`: the last entry of a path list.
        let last = std::env::split_paths(&cfg)
            .filter(|p| !p.as_os_str().is_empty())
            .last()
            .context("JJ_CONFIG is set but names no file")?;
        return Ok(if last.is_dir() {
            last.join("config.toml")
        } else {
            last
        });
    }
    if let Some(xdg) = env.var("XDG_CONFIG_HOME") {
        return Ok(Path::new(&xdg).join("jj").join("config.toml"));
    }
    let home = env
        .var("HOME")
        .or_else(|| env.var("USERPROFILE"))
        .context("HOME is not set; cannot locate the jj user config")?;
    Ok(Path::new(&home)
        .join(".config")
        .join("jj")
        .join("config.toml"))
}

/// jj's repo config file for the repo containing `env.cwd`.
fn repo_config_path(env: &JjEnv) -> Result<PathBuf> {
    if let Some(p) = env.jj_config_path("--repo") {
        return Ok(p);
    }
    repo_config_fallback(&env.cwd)
}

/// jj's repo config file found by walking up from `cwd` to a `.jj` directory.
fn repo_config_fallback(cwd: &Path) -> Result<PathBuf> {
    for dir in cwd.ancestors() {
        let dot_jj = dir.join(".jj");
        let repo = dot_jj.join("repo");
        if repo.is_dir() {
            return Ok(repo.join("config.toml"));
        }
        if repo.is_file() {
            // A secondary workspace: `.jj/repo` holds the repo dir's path,
            // relative to `.jj` unless absolute.
            let target = std::fs::read_to_string(&repo)
                .with_context(|| format!("reading {}", repo.display()))?;
            let target = dot_jj.join(target.trim());
            return Ok(target.join("config.toml"));
        }
    }
    bail!("not inside a jj repository (use --global to write your jj user config)")
}

/// yonk's marked block for a jj config file.
fn block() -> String {
    format!("{BLOCK_START}\n{JJ_SNIPPET}\n{BLOCK_END}\n")
}

/// Returns `text` with yonk's block present and current. Refuses, rather than
/// writing TOML jj would reject, when `merge-tools.yonk` is already defined
/// outside the block, when `merge-tools` is not a table, when the file ends
/// inside an unclosed value, and when keys follow an outdated block.
fn install_block(text: &str) -> Result<String> {
    let found = split_toml_block(text);
    let (before, after) = found.unwrap_or((text, ""));
    if defines_yonk_tool(before) || defines_yonk_tool(after) {
        bail!(
            "merge-tools.yonk is already defined outside yonk's block; \
             remove it or edit it by hand"
        );
    }
    let after_defs = definitions(after);
    if definitions(before)
        .iter()
        .chain(&after_defs)
        .any(|(kind, path)| {
            *kind != Kind::Table && matches!(path.as_slice(), [p] if p == "merge-tools")
        })
    {
        bail!(
            "merge-tools is not a table yonk can add to; \
             write it as [merge-tools.<name>] tables first"
        );
    }
    let block = block();
    if found.is_some() {
        if text[before.len()..text.len() - after.len()] == block {
            return Ok(text.to_owned());
        }
        if matches!(after_defs.first(), Some((Kind::Key, _))) {
            bail!(
                "keys right after yonk's block belong to its table; \
                 move them above the block or under their own table header"
            );
        }
        return Ok(format!("{before}{block}{after}"));
    }
    if !top_level_lines(text).1 {
        bail!("the file ends inside an unclosed string, array or inline table");
    }
    let separator = match text {
        "" => String::new(),
        t if t.ends_with('\n') => "\n".to_owned(),
        _ => format!("\n{NO_NEWLINE_NOTE}"),
    };
    Ok(format!("{text}{separator}{block}"))
}

/// Returns `text` without yonk's block; everything else is kept byte for byte,
/// except what `install_block` added before the block: a blank separator line,
/// or the note and the final newline the file did not have. That newline stays
/// if lines were added after the block: they would be glued to the line before.
///
/// Refuses when keys follow the block and the block has a table header: they
/// belong to that table, and without it they would silently join the table
/// before the block, or repeat a key there and make the file invalid.
fn remove_block(text: &str) -> Result<String> {
    let Some((before, after)) = split_toml_block(text) else {
        return Ok(text.to_owned());
    };
    let block = &text[before.len()..text.len() - after.len()];
    if starts_with_key(after) && definitions(block).iter().any(|(k, _)| *k != Kind::Key) {
        bail!(
            "keys right after yonk's block belong to its table; \
             delete them or move them under their own table header, \
             then uninstall again"
        );
    }
    let before = match before.strip_suffix(NO_NEWLINE_NOTE) {
        Some("") => "",
        Some(rest) if rest.ends_with('\n') => match after {
            "" => &rest[..rest.len() - 1],
            _ => rest,
        },
        // Drop only the separator line, keep the previous newline.
        _ if before.ends_with("\n\n") => &before[..before.len() - 1],
        _ => before,
    };
    Ok(format!("{before}{after}"))
}

/// Whether a key comes before any table header in TOML `after`, so that it
/// belongs to whichever table is open where `after` starts.
fn starts_with_key(after: &str) -> bool {
    matches!(definitions(after).first(), Some((Kind::Key, _)))
}

/// [`crate::setup::split_block`] for TOML: marker lines inside a multi-line
/// string or an array are the user's, not yonk's.
fn split_toml_block(text: &str) -> Option<(&str, &str)> {
    let mut start = None;
    for (offset, line) in top_level_lines(text).0 {
        match line.trim_end() {
            BLOCK_START => start = Some(offset),
            BLOCK_END => {
                if let Some(s) = start {
                    return Some((&text[..s], &text[offset + line.len()..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// The lines of TOML `text` that start outside any multi-line string, array or
/// inline table, with their offsets, and whether the end of `text` is outside
/// too. Lenient: never fails on invalid TOML.
fn top_level_lines(text: &str) -> (Vec<(usize, &str)>, bool) {
    let mut lines = Vec::new();
    let mut offset = 0;
    // The quote of the open multi-line string, and the open brackets.
    let mut open: Option<u8> = None;
    let mut depth = 0usize;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        if open.is_none() && depth == 0 {
            lines.push((start, line));
            // A table header, not an array.
            if content(line).starts_with('[') {
                continue;
            }
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while let Some(&c) = bytes.get(i) {
            if let Some(q) = open {
                if c == b'\\' && q == b'"' {
                    i += 2;
                } else if is_triple(bytes, i, q) {
                    open = None;
                    i += 3;
                    // The string may end in one or two quotes of its own.
                    for _ in 0..2 {
                        i += usize::from(bytes.get(i) == Some(&q));
                    }
                } else {
                    i += 1;
                }
                continue;
            }
            match c {
                b'#' => break,
                b'"' | b'\'' if is_triple(bytes, i, c) => {
                    open = Some(c);
                    i += 3;
                    continue;
                }
                b'"' | b'\'' => {
                    i += 1;
                    while let Some(&s) = bytes.get(i) {
                        if s == c {
                            break;
                        }
                        i += if s == b'\\' && c == b'"' { 2 } else { 1 };
                    }
                }
                b'[' | b'{' => depth += 1,
                b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
    }
    (lines, open.is_none() && depth == 0)
}

fn is_triple(bytes: &[u8], at: usize, quote: u8) -> bool {
    bytes.get(at..at + 3) == Some(&[quote; 3])
}

/// A line without surrounding space or a leading byte order mark.
fn content(line: &str) -> &str {
    line.strip_prefix('\u{feff}').unwrap_or(line).trim()
}

/// What a top-level TOML line defines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `[path]`
    Table,
    /// `[[path]]`
    Array,
    /// `path = value`
    Key,
}

/// The full path each top-level line of TOML `text` defines, in order.
fn definitions(text: &str) -> Vec<(Kind, Vec<String>)> {
    let mut table = Vec::new();
    let mut out = Vec::new();
    for (_, line) in top_level_lines(text).0 {
        let line = content(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (kind, path) = if let Some(name) = line.strip_prefix("[[") {
            (Kind::Array, key_path(name))
        } else if let Some(name) = line.strip_prefix('[') {
            (Kind::Table, key_path(name))
        } else {
            let mut path = table.clone();
            path.extend(key_path(line));
            (Kind::Key, path)
        };
        if kind != Kind::Key {
            table.clone_from(&path);
        }
        out.push((kind, path));
    }
    out
}

/// The dotted key `s` starts with, unquoted. Lenient: stops at the first thing
/// that is not part of a key.
fn key_path(s: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let mut part = String::new();
        if let Some(quote) = chars.next_if(|c| matches!(c, '"' | '\'')) {
            while let Some(c) = chars.next().filter(|c| *c != quote) {
                if c != '\\' || quote == '\'' {
                    part.push(c);
                    continue;
                }
                let digits = match chars.next() {
                    Some('u') => 4,
                    Some('U') => 8,
                    Some('x') => 2,
                    Some(c) => {
                        part.push(c);
                        continue;
                    }
                    None => break,
                };
                let mut code = 0u32;
                for _ in 0..digits {
                    let Some(d) = chars.peek().and_then(|c| c.to_digit(16)) else {
                        break;
                    };
                    chars.next();
                    code = (code << 4) | d;
                }
                part.extend(char::from_u32(code));
            }
        } else {
            let bare =
                |c: &char| !c.is_whitespace() && !matches!(c, '.' | '=' | ']' | '#' | '"' | '\'');
            while let Some(c) = chars.next_if(bare) {
                part.push(c);
            }
            if part.is_empty() {
                return path;
            }
        }
        path.push(part);
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.next_if_eq(&'.').is_none() {
            return path;
        }
    }
}

/// Whether TOML `text` defines the `merge-tools.yonk` table in any spelling yonk
/// can recognise: a `[merge-tools.yonk]` header (or a sub-table), a dotted
/// `merge-tools.yonk.*` key, or a `yonk` key under `[merge-tools]`.
pub(crate) fn defines_yonk_tool(text: &str) -> bool {
    definitions(text)
        .iter()
        .any(|(_, path)| matches!(path.as_slice(), [a, b, ..] if a == "merge-tools" && b == "yonk"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "yonk-jj-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A temp dir with a fake HOME and a `repo/.jj/repo` dir; jj is never run.
    fn sandbox() -> (TempDir, JjEnv) {
        let root = TempDir::new("sb");
        let home = root.0.join("home");
        let repo = root.0.join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(repo.join(".jj").join("repo")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let env = JjEnv {
            cwd: repo.join("src"),
            vars: vec![
                ("HOME".into(), home.clone().into()),
                ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
                ("JJ_CONFIG".into(), OsString::new()),
            ],
            jj: None,
        };
        (root, env)
    }

    fn run_jj(env: &JjEnv, args: JjArgs) -> String {
        let mut out = Vec::new();
        execute(&args, env, &mut out).expect("setup --jj succeeds");
        String::from_utf8(out).unwrap()
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_default()
    }

    /// A minimal TOML reader for the subset yonk writes: `[table]` headers and
    /// `key = value` lines. Returns (table, key, raw value) triples.
    fn toml_entries(text: &str) -> Vec<(String, String, String)> {
        let mut table = String::new();
        let mut out = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(h) = line.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
                table = h.trim().to_owned();
                continue;
            }
            let (k, v) = line.split_once('=').expect("key = value line");
            out.push((table.clone(), k.trim().to_owned(), v.trim().to_owned()));
        }
        out
    }

    fn yonk_tool(text: &str) -> Vec<(String, String)> {
        toml_entries(text)
            .into_iter()
            .filter(|(t, _, _)| t == "merge-tools.yonk")
            .map(|(_, k, v)| (k, v))
            .collect()
    }

    fn expected_tool() -> Vec<(String, String)> {
        [
            ("program", r#""yonk""#),
            (
                "merge-args",
                r#"["merge", "--output", "$output", "--marker-size", "$marker_length", "--", "$base", "$left", "$right", "$path"]"#,
            ),
            ("merge-conflict-exit-codes", "[1]"),
            ("merge-tool-edits-conflict-markers", "true"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    #[test]
    fn writes_toml_into_temp_user_config() {
        let (tmp, env) = sandbox();
        let cfg = tmp.0.join("home/.config/jj/config.toml");
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&cfg, "[user]\nname = \"A\"\nemail = \"a@example.com\"\n").unwrap();
        let out = run_jj(
            &env,
            JjArgs {
                global: true,
                ..JjArgs::default()
            },
        );
        assert!(out.contains("jj user config"), "{out}");
        let text = read(&cfg);
        assert_eq!(yonk_tool(&text), expected_tool(), "{text}");
        // The user's own settings are untouched and still in their table.
        let entries = toml_entries(&text);
        assert!(entries.contains(&("user".into(), "name".into(), "\"A\"".into())));
        assert!(text.starts_with("[user]\nname = \"A\"\nemail = \"a@example.com\"\n\n"));
        assert!(
            !tmp.0.join("repo/.jj/repo/config.toml").exists(),
            "repo untouched"
        );
    }

    #[test]
    fn repo_scope_writes_repo_config_from_a_subdirectory() {
        let (tmp, env) = sandbox();
        run_jj(&env, JjArgs::default());
        let text = read(&tmp.0.join("repo/.jj/repo/config.toml"));
        assert_eq!(text, block());
        assert_eq!(yonk_tool(&text), expected_tool());
        assert!(!tmp.0.join("home/.config/jj/config.toml").exists());
    }

    #[test]
    fn jj_config_env_var_picks_the_user_file() {
        let (tmp, mut env) = sandbox();
        let a = tmp.0.join("a.toml");
        let b = tmp.0.join("b.toml");
        let list = std::env::join_paths([&a, &b]).unwrap();
        env.vars.push(("JJ_CONFIG".into(), list));
        run_jj(
            &env,
            JjArgs {
                global: true,
                ..JjArgs::default()
            },
        );
        assert!(!a.exists());
        assert_eq!(yonk_tool(&read(&b)), expected_tool());
    }

    #[test]
    fn secondary_workspace_follows_repo_pointer() {
        let (tmp, mut env) = sandbox();
        let ws = tmp.0.join("ws");
        std::fs::create_dir_all(ws.join(".jj")).unwrap();
        std::fs::write(ws.join(".jj/repo"), "../../repo/.jj/repo").unwrap();
        env.cwd = ws;
        run_jj(&env, JjArgs::default());
        let text = read(&tmp.0.join("repo/.jj/repo/config.toml"));
        assert_eq!(yonk_tool(&text), expected_tool());
    }

    #[test]
    fn rerun_is_idempotent_and_uninstall_restores() {
        let (tmp, env) = sandbox();
        let cfg = tmp.0.join("repo/.jj/repo/config.toml");
        let original = "[ui]\ndefault-command = \"log\"\n";
        std::fs::write(&cfg, original).unwrap();
        run_jj(&env, JjArgs::default());
        let first = read(&cfg);
        let out = run_jj(&env, JjArgs::default());
        assert!(out.contains("already up to date"), "{out}");
        assert_eq!(read(&cfg), first);
        assert_eq!(first.matches("[merge-tools.yonk]").count(), 1);

        let uninstall = JjArgs {
            uninstall: true,
            ..JjArgs::default()
        };
        run_jj(&env, uninstall);
        assert_eq!(read(&cfg), original);
        run_jj(&env, uninstall);
        assert_eq!(read(&cfg), original, "second uninstall is a no-op");
    }

    #[test]
    fn dry_run_writes_nothing() {
        let (tmp, env) = sandbox();
        let out = run_jj(
            &env,
            JjArgs {
                dry_run: true,
                ..JjArgs::default()
            },
        );
        assert!(out.contains("would write merge-tools.yonk"), "{out}");
        assert!(out.contains(JJ_SNIPPET), "{out}");
        assert!(!tmp.0.join("repo/.jj/repo/config.toml").exists());
    }

    #[test]
    fn outside_a_jj_repo_is_an_error_not_a_panic() {
        let (tmp, mut env) = sandbox();
        env.cwd = tmp.0.join("home");
        let err = execute(&JjArgs::default(), &env, &mut Vec::new()).unwrap_err();
        assert!(
            err.to_string().contains("not inside a jj repository"),
            "{err}"
        );
    }

    #[test]
    fn hand_written_tool_is_refused_not_duplicated() {
        let cases = [
            "[merge-tools.yonk]\nprogram = \"yonk\"\n",
            "[merge-tools.yonk.extra]\nx = 1\n",
            "merge-tools.yonk.program = \"yonk\"\n",
            "[merge-tools]\nyonk.program = \"yonk\"\n",
            "[ \"merge-tools\" . \"yonk\" ]\nprogram = \"yonk\"\n",
        ];
        for text in cases {
            assert!(install_block(text).is_err(), "should refuse: {text:?}");
        }
        let fine = [
            "",
            "[merge-tools.meld]\nprogram = \"meld\"\n",
            "# [merge-tools.yonk] in a comment\n",
            "[ui]\nmerge-editor = \"yonk\"\n",
        ];
        for text in fine {
            let got = install_block(text).expect(text);
            let headers = got
                .lines()
                .filter(|l| l.trim() == "[merge-tools.yonk]")
                .count();
            assert_eq!(headers, 1, "{got}");
        }
    }

    #[test]
    fn block_edits_table() {
        let b = block();
        let cases: &[(&str, String, String)] = &[
            ("empty", String::new(), b.clone()),
            (
                "no trailing newline",
                "a = 1".into(),
                format!("a = 1\n{NO_NEWLINE_NOTE}{b}"),
            ),
            (
                "stale block replaced in place",
                format!("a = 1\n{BLOCK_START}\n[merge-tools.yonk]\nprogram = \"old\"\n{BLOCK_END}\n[z]\n"),
                format!("a = 1\n{b}[z]\n"),
            ),
        ];
        for (name, input, want) in cases {
            assert_eq!(&install_block(input).unwrap(), want, "install: {name}");
            assert_eq!(&install_block(want).unwrap(), want, "idempotent: {name}");
        }
        assert_eq!(remove_block(&format!("a = 1\n\n{b}")).unwrap(), "a = 1\n");
        assert_eq!(remove_block(&b).unwrap(), "");
        assert_eq!(
            remove_block("a\n# >>> yonk\nno end\n").unwrap(),
            "a\n# >>> yonk\nno end\n"
        );
    }

    #[test]
    fn uninstall_refuses_loose_keys() {
        let b = block();
        let in_ui = format!("[ui]\na = 1\n\n{b}extra = 1\n");
        let cases = [
            ("after a table", in_ui.clone()),
            ("nothing before", format!("{b}extra = 1\n")),
            (
                "blank line and comment between",
                format!("{b}\n# note\nextra = 1\n"),
            ),
            ("CRLF", in_ui.replace('\n', "\r\n")),
            (
                "stale block",
                format!("{BLOCK_START}\n[merge-tools.yonk]\nprogram = \"old\"\n{BLOCK_END}\nextra = 1\n"),
            ),
            (
                "header look-alike inside the value",
                format!("{b}s = '''\n[foo]\n'''\n"),
            ),
            (
                "no-newline note",
                format!("a = 1\n{NO_NEWLINE_NOTE}{b}extra = 1\n"),
            ),
        ];
        for (name, text) in cases {
            assert!(remove_block(&text).is_err(), "should refuse: {name}");
        }
    }

    #[test]
    fn uninstall_allows_what_stays_put() {
        let b = block();
        let cases = [
            (
                format!("[ui]\na = 1\n\n{b}[z]\nk = 1\n"),
                "[ui]\na = 1\n[z]\nk = 1\n",
            ),
            (format!("{b}[[z]]\nk = 1\n"), "[[z]]\nk = 1\n"),
            (format!("{b}# note\n"), "# note\n"),
            // No header in the block: the key is already in `[ui]`.
            (
                format!("[ui]\n{BLOCK_START}\n{BLOCK_END}\nk = 1\n"),
                "[ui]\nk = 1\n",
            ),
        ];
        for (text, want) in cases {
            assert_eq!(remove_block(&text).unwrap(), want, "{text:?}");
        }
    }

    #[test]
    fn refused_uninstall_leaves_the_file_alone() {
        let (tmp, env) = sandbox();
        let cfg = tmp.0.join("repo/.jj/repo/config.toml");
        let b = block();
        let text = format!("[ui]\na = 1\n\n{b}extra = 1\n");
        std::fs::write(&cfg, &text).unwrap();
        for dry_run in [true, false] {
            let args = JjArgs {
                uninstall: true,
                dry_run,
                ..JjArgs::default()
            };
            let err = execute(&args, &env, &mut Vec::new()).unwrap_err();
            let err = format!("{err:#}");
            assert!(err.contains(&cfg.display().to_string()), "{err}");
            assert!(err.contains("keys right after yonk's block"), "{err}");
            assert_eq!(read(&cfg), text, "dry_run: {dry_run}");
        }

        // Following the advice in the message makes it work.
        std::fs::write(&cfg, format!("[ui]\na = 1\n\n{b}[mine]\nextra = 1\n")).unwrap();
        run_jj(
            &env,
            JjArgs {
                uninstall: true,
                ..JjArgs::default()
            },
        );
        assert_eq!(read(&cfg), "[ui]\na = 1\n[mine]\nextra = 1\n");
    }
}

/// Installing and removing the block leaves the rest of a jj config alone.
#[cfg(test)]
mod properties {
    use super::*;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::collections::BTreeMap;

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

    // --- the generator ------------------------------------------------------

    /// A jj config. Every piece of text ends in `\n`; `render` applies CRLF.
    #[derive(Clone, Debug)]
    struct Model {
        /// The root entries, then one section per table, header first.
        sections: Vec<Vec<String>>,
        /// Yonk's block and the section it stands before (never the root).
        block: Option<(usize, String)>,
        /// One unmatched top-level marker is among the user's lines. Never
        /// two: a lone start and a later lone end look like yonk's block.
        orphan: bool,
        crlf: bool,
        final_newline: bool,
    }

    impl Model {
        fn render(&self) -> String {
            let mut text = String::new();
            for i in 0..=self.sections.len() {
                if let Some((_, block)) = self.block.as_ref().filter(|(at, _)| *at == i) {
                    text.push_str(block);
                }
                text.extend(
                    self.sections
                        .get(i)
                        .into_iter()
                        .flatten()
                        .map(String::as_str),
                );
            }
            if self.crlf {
                text = text.replace('\n', "\r\n");
            }
            if !self.final_newline {
                let end = text.trim_end_matches(['\r', '\n']).len();
                text.truncate(end);
            }
            text
        }

        fn chunks(&self) -> impl Iterator<Item = &str> {
            self.sections.iter().flatten().map(String::as_str)
        }
    }

    fn is_string(chunk: &str) -> bool {
        chunk.contains("\"\"\"") || chunk.contains("'''")
    }

    fn has_marker_line(chunk: &str) -> bool {
        chunk.lines().any(|l| l == BLOCK_START || l == BLOCK_END)
    }

    /// One entry; `n` keeps its key unique, `lines` fill multi-line values.
    fn entry(kind: u8, lines: &[u8], n: usize) -> String {
        let pool = |basic: bool| -> String {
            let line = |l: &u8| match l {
                0 | 1 => BLOCK_START,
                2 | 3 => BLOCK_END,
                4 => "[merge-tools.yonk]",
                5 => "[foo]",
                6 => "yonk.program = 1",
                7 if basic => r#"\"""] \\"#,
                7 => r#"""" {\"#,
                _ => "é \"\" '' # [",
            };
            lines.iter().map(|l| format!("{}\n", line(l))).collect()
        };
        match kind {
            0 => format!("k{n} = {n}\n"),
            1 => format!("k{n} = \"a # [ = {{ ' \\\" \\\\\" # \"\"\" [\n"),
            2 => format!("k{n} = 'c:\\' # it's [\n"),
            3 => format!("k{n}.x.\"y.z\" = true\nk{n}.w = \"\"\n"),
            4 => format!("k{n} = {{ a = 1, b.c = \"}}\", d = [1, 2] }}\n"),
            5 | 6 => {
                let item = |l: &u8| match l {
                    0 | 1 => format!("{BLOCK_START}\n"),
                    2 | 3 => format!("{BLOCK_END}\n"),
                    4 => "  [\"merge-tools.yonk\"],\n".into(),
                    5 => "[1, 2],\n".into(),
                    6 => "  \"]\", # ] \"\"\"\n".into(),
                    _ => "  { a = ']' },\n".into(),
                };
                let items: String = lines.iter().map(item).collect();
                format!("k{n} = [ # [\n{items}]\n")
            }
            7 => format!("k{n} = \"\"\"\n{}\"\"\"\n", pool(true)),
            // The string's own last character is a quote.
            8 => format!("k{n} = \"\"\"{}x\"\"\"\" # \"\"\"\n", pool(true)),
            9 => format!("k{n} = '''\n{}''' # '''\n", pool(false)),
            10 => format!("\"k[{n}\" = -{n}\n"),
            11 => format!("# note {n} \"\"\" [\n"),
            _ => "\n".into(),
        }
    }

    /// A table header. The `merge-tools` ones only when `tools` is set.
    fn header(kind: u8, n: usize, tools: &mut bool) -> String {
        match kind {
            0 => format!("[t{n}.sub] # ]\n"),
            1 => format!("[[a{n}]]\nx = 1\n[[a{n}]]\n"),
            2 => format!("[\"q.{n}\"]\n"),
            3 | 4 if *tools => format!("[merge-tools.meld{n}]\n"),
            // At most once.
            5 if std::mem::take(tools) => "[merge-tools]\n".into(),
            _ => format!("[t{n}]\n"),
        }
    }

    /// Definitions yonk must not add its table to: for the root (`true`) or as
    /// a section of their own.
    const CLASHES: [(bool, &str); 14] = [
        (false, "[merge-tools.yonk]\nprogram = \"x\"\n"),
        (false, "[merge-tools.yonk.sub]\nx = 1\n"),
        (false, "[ \"merge-tools\" . 'yonk' ]\nprogram = \"x\"\n"),
        (false, "[\"merge\\u002dtools\".yonk]\nprogram = \"x\"\n"),
        (false, "[merge-tools]\nyonk.program = \"x\"\n"),
        (false, "[merge-tools]\nyonk = { program = \"x\" }\n"),
        (
            false,
            "[merge-tools]\ns = '''\n[foo]\n'''\nyonk.program = 1\n",
        ),
        (
            false,
            "[merge-tools]\na = [\n[1],\n]\n\"\\U00000079onk\".x = 1\n",
        ),
        (true, "merge-tools.yonk.program = \"x\"\n"),
        (true, "'merge-tools' . \"yonk\" = { program = \"x\" }\n"),
        // Not yonk's tool, but not a table that can be added to either.
        (true, "merge-tools = { meld = { program = \"x\" } }\n"),
        (true, "\"merge-tools\" = 1\n"),
        (false, "[[merge-tools]]\nx = 1\n"),
        (false, "[[ 'merge-tools' ]]\n"),
    ];
    const TOOL_CLASHES: usize = 10;

    const STALE: [&str; 3] = [
        "[merge-tools.yonk]\nprogram = \"old\"\n",
        "[merge-tools.yonk]\nmerge-args = [\n  \"merge\", # ]\n]\n\n# old\n",
        "",
    ];

    fn model(clash: Option<usize>) -> impl Strategy<Value = Model> {
        let entries = |max| {
            let lines = prop::collection::vec(0u8..9, 0..6);
            prop::collection::vec((0u8..13, lines), 0..max)
        };
        (
            entries(5),
            prop::collection::vec((0u8..7, entries(4)), 0..5),
            // 0 and 1: none; 2 and 3: current; then the stale ones.
            (0usize..4 + STALE.len(), any::<Index>()),
            prop::option::weighted(0.3, (any::<bool>(), any::<Index>(), any::<Index>())),
            any::<bool>(),
            any::<bool>(),
            any::<Index>(),
        )
            .prop_map(
                move |(root, tables, (block_kind, block_at), orphan, crlf, final_newline, at)| {
                    let mut n = 0;
                    let mut next = || {
                        n += 1;
                        n
                    };
                    let mut tools = clash.is_none();
                    let mut sections = vec![Vec::new()];
                    sections[0].extend(root.iter().map(|(k, l)| entry(*k, l, next())));
                    for (kind, entries) in &tables {
                        let mut section = vec![header(*kind, next(), &mut tools)];
                        section.extend(entries.iter().map(|(k, l)| entry(*k, l, next())));
                        sections.push(section);
                    }
                    if let Some((in_root, text)) = clash.map(|c| CLASHES[c]) {
                        if in_root {
                            let i = at.index(sections[0].len() + 1);
                            sections[0].insert(i, text.into());
                        } else {
                            let i = 1 + at.index(sections.len());
                            sections.insert(i, vec![text.into()]);
                        }
                    }
                    if let Some((start, section, i)) = &orphan {
                        let marker = if *start { BLOCK_START } else { BLOCK_END };
                        let section = section.index(sections.len());
                        let i = i.index(sections[section].len() + 1);
                        sections[section].insert(i, format!("{marker}\n"));
                    }
                    let block_text = match block_kind {
                        0 | 1 => None,
                        2 | 3 => Some(block()),
                        k => Some(format!("{BLOCK_START}\n{}{BLOCK_END}\n", STALE[k - 4])),
                    };
                    Model {
                        block: block_text.map(|b| (1 + block_at.index(sections.len()), b)),
                        sections,
                        orphan: orphan.is_some(),
                        crlf,
                        final_newline,
                    }
                },
            )
    }

    fn clashing() -> impl Strategy<Value = (usize, Model)> {
        (0..CLASHES.len()).prop_flat_map(|c| (Just(c), model(Some(c))))
    }

    /// Marker and TOML soup, and model or installed text cut at any character.
    fn garbage() -> impl Strategy<Value = String> {
        let fragment = prop_oneof![
            8 => prop::sample::select(vec![
                "# >>> yonk\n",
                "# <<< yonk\n",
                "# >>> yonk",
                "# <<< yonk",
                "\"\"\"",
                "'''",
                "\"",
                "'",
                "[",
                "]",
                "{",
                "}",
                "\\",
                "\\u00",
                "\r",
                "\n",
                "\r\n",
                "\u{feff}",
                "é",
                "#",
                ".",
                " = ",
                "k = 1\n",
                "k = [\n",
                "[t]\n",
                "[merge-tools]\n",
                "[merge-tools.yonk]\n",
                "merge-tools",
                "yonk",
            ])
            .prop_map(str::to_owned),
            1 => any::<char>().prop_map(String::from),
        ];
        let any_model = prop_oneof![model(None), clashing().prop_map(|(_, m)| m)];
        let cut = (any_model, any::<bool>(), any::<Index>()).prop_map(|(m, install, at)| {
            let mut text = m.render();
            if install {
                text = install_block(&text).unwrap_or(text);
            }
            let mut end = at.index(text.len() + 1);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text
        });
        prop_oneof![
            prop::collection::vec(fragment, 0..16).prop_map(|v| v.concat()),
            cut
        ]
    }

    // --- a strict reader for the generator's TOML ---------------------------
    // Independent of the code under test: it calls none of its helpers.

    type Path = Vec<String>;

    #[derive(Debug)]
    enum Node {
        Value(String),
        /// Has its own header.
        Table,
        /// Only named by the header of a table inside it.
        Implicit,
        /// Made by a dotted key.
        Dotted,
        /// `[[x]]`, with the number of elements so far.
        Array(usize),
    }

    fn eat(s: &mut &str, token: &str) -> Option<()> {
        *s = s.strip_prefix(token)?;
        Some(())
    }

    fn blank(s: &mut &str) {
        *s = s.trim_start_matches([' ', '\t']);
    }

    /// Skips space and a comment, then needs a line end or the end of the text.
    fn line_end(s: &mut &str) -> Option<()> {
        blank(s);
        if s.starts_with('#') {
            *s = &s[s.find('\n').unwrap_or(s.len())..];
        }
        if s.is_empty() {
            return Some(());
        }
        eat(s, "\r\n").or_else(|| eat(s, "\n"))
    }

    /// Skips space, comments and line ends inside an array.
    fn array_space(s: &mut &str) {
        loop {
            blank(s);
            if s.is_empty() || !s.starts_with(['#', '\r', '\n']) || line_end(s).is_none() {
                return;
            }
        }
    }

    fn read_key(s: &mut &str) -> Option<Path> {
        let mut path = Vec::new();
        loop {
            blank(s);
            let quote = s.chars().next().filter(|c| matches!(c, '"' | '\''));
            let part = if let Some(q) = quote {
                let (part, rest) = s[1..].split_once(q)?;
                *s = rest;
                part
            } else {
                let bare = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
                let (part, rest) = s.split_at(s.find(|c| !bare(c)).unwrap_or(s.len()));
                *s = rest;
                part
            };
            if part.contains(['\\', '\n']) || (part.is_empty() && quote.is_none()) {
                return None;
            }
            path.push(part.to_owned());
            blank(s);
            if eat(s, ".").is_none() {
                return Some(path);
            }
        }
    }

    fn read_value(s: &mut &str) -> Option<()> {
        for (quote, multi) in [("\"\"\"", true), ("'''", true), ("\"", false), ("'", false)] {
            if eat(s, quote).is_none() {
                continue;
            }
            while eat(s, quote).is_none() {
                let mut chars = s.chars();
                match chars.next()? {
                    '\n' if !multi => return None,
                    '\\' if quote.starts_with('"') => {
                        chars.next()?;
                    }
                    _ => {}
                }
                *s = chars.as_str();
            }
            if multi {
                let _ = eat(s, &quote[..1]).and_then(|()| eat(s, &quote[..1]));
            }
            return Some(());
        }
        if eat(s, "[").is_some() {
            loop {
                array_space(s);
                if eat(s, "]").is_some() {
                    return Some(());
                }
                read_value(s)?;
                array_space(s);
                if eat(s, ",").is_none() {
                    return eat(s, "]");
                }
            }
        }
        if eat(s, "{").is_some() {
            loop {
                read_key(s)?;
                eat(s, "=")?;
                blank(s);
                read_value(s)?;
                blank(s);
                if eat(s, ",").is_none() {
                    return eat(s, "}");
                }
            }
        }
        let end = s
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .unwrap_or(s.len());
        let (word, rest) = s.split_at(end);
        *s = rest;
        (word == "true" || word == "false" || word.parse::<i64>().is_ok()).then_some(())
    }

    /// Every value in `text` by its path, as written; elements of `[[x]]` are
    /// numbered. `None` when `text` is not valid TOML.
    fn read(text: &str) -> Option<BTreeMap<Path, String>> {
        let mut nodes: BTreeMap<Path, Node> = BTreeMap::new();
        let mut table = Path::new();
        let mut s = text;
        while !s.is_empty() {
            blank(&mut s);
            if s.is_empty() || s.starts_with(['#', '\r', '\n']) {
                line_end(&mut s)?;
                continue;
            }
            if eat(&mut s, "[").is_some() {
                let array = eat(&mut s, "[").is_some();
                let mut name = read_key(&mut s)?;
                eat(&mut s, if array { "]]" } else { "]" })?;
                line_end(&mut s)?;
                let last = name.pop()?;
                table.clear();
                for part in name {
                    table.push(part);
                    match nodes.entry(table.clone()).or_insert(Node::Implicit) {
                        Node::Value(_) => return None,
                        Node::Array(n) => table.push(n.to_string()),
                        _ => {}
                    }
                }
                table.push(last);
                let node = match (nodes.get(&table), array) {
                    (None | Some(Node::Implicit), false) => Node::Table,
                    (None, true) => Node::Array(1),
                    (Some(Node::Array(n)), true) => Node::Array(n + 1),
                    _ => return None,
                };
                let element = match node {
                    Node::Array(n) => Some(n.to_string()),
                    _ => None,
                };
                nodes.insert(table.clone(), node);
                table.extend(element);
                continue;
            }
            let mut name = read_key(&mut s)?;
            eat(&mut s, "=")?;
            blank(&mut s);
            let from = s;
            read_value(&mut s)?;
            let raw = &from[..from.len() - s.len()];
            line_end(&mut s)?;
            let last = name.pop()?;
            let mut path = table.clone();
            for part in name {
                path.push(part);
                match nodes.entry(path.clone()).or_insert(Node::Dotted) {
                    Node::Dotted => {}
                    _ => return None,
                }
            }
            path.push(last);
            if nodes.insert(path, Node::Value(raw.to_owned())).is_some() {
                return None;
            }
        }
        let value = |(path, node)| match node {
            Node::Value(raw) => Some((path, raw)),
            _ => None,
        };
        Some(nodes.into_iter().filter_map(value).collect())
    }

    /// `read`, split into (yonk's tool, everything else).
    #[allow(clippy::type_complexity)]
    fn read_split(text: &str) -> Option<(BTreeMap<Path, String>, BTreeMap<Path, String>)> {
        let is_yonk = |p: &Path| p.len() > 2 && p[0] == "merge-tools" && p[1] == "yonk";
        Some(read(text)?.into_iter().partition(|(p, _)| is_yonk(p)))
    }

    #[test]
    fn reader_is_strict() {
        for bad in [
            "a = 1\na = 2\n",
            "[a]\n[a]\n",
            "a = 1\n[a.b]\n",
            "a = {b = 1}\n[a.c]\n",
            "[[a]]\n[a]\n",
            "a.b = 1\n[a]\n",
            "a = \"\"\"\nx\n",
            "a = [1,\n",
            "a = \"x\n\"\n",
            "a = 1 b = 2\n",
            "a =\n",
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
        let got = read("a.b = 1\r\n[[t]]\nx = [ # ]\n1]\n[[t]]\nx = '''\n#'''").unwrap();
        let got: Vec<_> = got.iter().map(|(p, v)| (p.join("/"), v.as_str())).collect();
        let want = [("a/b", "1"), ("t/1/x", "[ # ]\n1]"), ("t/2/x", "'''\n#'''")];
        assert_eq!(got, want.map(|(p, v)| (p.to_owned(), v)));
    }

    // --- the properties -----------------------------------------------------

    /// Install, when it succeeds, is undone by remove and is idempotent.
    fn check_install(text: &str) -> std::result::Result<bool, TestCaseError> {
        let removed = remove_block(text).ok();
        if split_toml_block(text).is_none() {
            prop_assert_eq!(removed.as_deref(), Some(text));
        }
        let Ok(once) = install_block(text) else {
            return Ok(false);
        };
        prop_assert_eq!(remove_block(&once).ok(), removed);
        prop_assert_eq!(install_block(&once).ok(), Some(once));
        Ok(true)
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn round_trip(m in model(None)) {
            let text = m.render();
            let once = install_block(&text).unwrap();
            let back = remove_block(&once).unwrap();
            prop_assert_eq!(&back, &remove_block(&text).unwrap());
            prop_assert!(defines_yonk_tool(&once));
            prop_assert!(!defines_yonk_tool(&back));
            if m.block.is_none() {
                prop_assert_eq!(back, text);
            }
        }

        #[test]
        fn install_twice_is_once(m in model(None)) {
            let once = install_block(&m.render()).unwrap();
            prop_assert_eq!(install_block(&once).unwrap(), once);
        }

        #[test]
        fn stays_valid_and_keeps_values(m in model(None)) {
            let text = m.render();
            let before = read_split(&text);
            prop_assert!(before.is_some(), "the model is not valid TOML");
            let once = install_block(&text).unwrap();
            let after = read_split(&once);
            prop_assert!(after.is_some(), "install broke the TOML: {}", once);
            let (yonk, others) = after.unwrap();
            prop_assert_eq!(others, before.unwrap().1);
            prop_assert_eq!(yonk, read(&block()).unwrap());
        }

        #[test]
        fn existing_tool_is_refused((clash, m) in clashing()) {
            let text = m.render();
            prop_assert!(install_block(&text).is_err());
            if clash < TOOL_CLASHES {
                prop_assert!(defines_yonk_tool(&text));
            }
        }

        /// A key right after the block keeps its table, or nothing is removed.
        #[test]
        fn uninstall_never_moves_keys(m in model(None)) {
            let text = m.render();
            let Some((before, after)) = split_toml_block(&text) else {
                return Ok(());
            };
            let (head, _) = text.split_at(text.len() - after.len());
            let newline = if head.ends_with('\n') { "" } else { "\n" };
            let with_loose = format!("{head}{newline}loose = 1\n{after}");
            let back = remove_block(&with_loose);
            if head[before.len()..].contains("[merge-tools.yonk]") {
                prop_assert!(back.is_err());
            } else {
                let kept = read_split(&back.unwrap()).unwrap().1;
                prop_assert_eq!(kept, read_split(&with_loose).unwrap().1);
            }
        }

        #[test]
        fn never_panics(g in garbage()) {
            defines_yonk_tool(&g);
            check_install(&g)?;
        }
    }

    /// The properties above must not hold only because nothing is there to edit.
    #[test]
    fn generator_reaches_the_code() {
        let counts: [Cell<u32>; 10] = Default::default();
        let count = |i: usize, yes: bool| counts[i].set(counts[i].get() + u32::from(yes));
        TestRunner::new(config())
            .run(&model(None), |m| {
                let text = m.render();
                let once = install_block(&text).unwrap();
                let whole = split_toml_block(&text).is_some();
                prop_assert_eq!(whole, m.block.is_some());
                count(0, !whole && once.len() > text.len());
                count(1, whole && once != text);
                count(2, whole && once == text);
                count(3, m.chunks().any(|c| is_string(c) && has_marker_line(c)));
                let in_array = |c: &str| c.contains(" = [ #") && has_marker_line(c);
                count(4, m.chunks().any(in_array));
                count(5, m.orphan);
                count(6, text.contains("\r\n"));
                count(7, !text.is_empty() && !text.ends_with('\n'));
                Ok(())
            })
            .unwrap();
        TestRunner::new(config())
            .run(&clashing(), |(_, m)| {
                count(8, install_block(&m.render()).is_err());
                Ok(())
            })
            .unwrap();
        TestRunner::new(config())
            .run(&garbage(), |g| {
                count(9, check_install(&g)?);
                Ok(())
            })
            .unwrap();
        let names = [
            "appended",
            "stale block replaced",
            "current block",
            "marker inside a string",
            "marker inside an array",
            "orphan marker",
            "CRLF",
            "no final newline",
            "clash refused",
            "garbage installed",
        ];
        for (name, n) in names.iter().zip(&counts) {
            assert!(n.get() >= 10, "{name}: {}", n.get());
        }
    }

    /// Bugs found while writing the properties.
    #[test]
    fn regressions() {
        let b = block();
        let stale = format!("{BLOCK_START}\n[merge-tools.yonk]\nprogram = \"old\"\n{BLOCK_END}\n");
        // Appended, and removed again byte for byte.
        for text in [
            // The final newline install added stayed after removal.
            "a = 1",
            "a = 1\r",
            // Marker lines inside a value were taken for yonk's block.
            "a = \"\"\"\n# >>> yonk\nmine\n# <<< yonk\n\"\"\"\n",
            "a = '''\n# >>> yonk\nmine\n# <<< yonk\n'''\n",
            "a = [\n# >>> yonk\n1,\n# <<< yonk\n]\n",
        ] {
            let once = install_block(text).unwrap();
            assert!(once.starts_with(text) && once.ends_with(&b), "{once}");
            assert_eq!(install_block(&once).unwrap(), once, "{text:?}");
            assert_eq!(remove_block(&once).unwrap(), text, "{text:?}");
            assert_eq!(remove_block(text).unwrap(), text, "{text:?}");
        }
        for text in [
            // A `[foo]` line inside a string hid the tool below it.
            "[merge-tools]\ns = \"\"\"\n[foo]\n\"\"\"\nyonk.program = 1\n",
            // Not a table: the block would make the file invalid.
            "merge-tools = { meld = { program = \"meld\" } }\n",
            "[[merge-tools]]\nx = 1\n",
            // The block would land inside the value.
            "a = \"\"\"\n",
            "a = [\n",
            "a = {",
            // The key belongs to yonk's table and could be repeated there.
            &format!("{stale}merge-conflict-exit-codes = [1]\n"),
        ] {
            assert!(install_block(text).is_err(), "should refuse: {text:?}");
        }
        // With a current block there is nothing to write, so nothing to refuse.
        let loose = format!("{b}extra = 1\n");
        assert_eq!(install_block(&loose).unwrap(), loose);
        // A table added after the block is not glued to the line before it.
        let added = format!("{}[z]\n", install_block("a = 1").unwrap());
        assert_eq!(remove_block(&added).unwrap(), "a = 1\n[z]\n");
    }
}
