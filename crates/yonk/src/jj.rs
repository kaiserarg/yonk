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

use crate::setup::{split_block, BLOCK_END, BLOCK_START, JJ_SNIPPET};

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
        install_block(&existing).with_context(|| format!("updating {}", path.display()))?
    };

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

/// Returns `text` with yonk's block present and current. Refuses (rather
/// than writing a duplicate TOML table jj would reject) when `merge-tools.yonk`
/// is already defined outside the block.
fn install_block(text: &str) -> Result<String> {
    let (before, after) = split_block(text).unwrap_or((text, ""));
    if defines_yonk_tool(before) || defines_yonk_tool(after) {
        bail!(
            "merge-tools.yonk is already defined outside yonk's block; \
             remove it or edit it by hand"
        );
    }
    if split_block(text).is_some() {
        return Ok(format!("{before}{}{after}", block()));
    }
    let mut out = String::with_capacity(text.len() + 300);
    out.push_str(text);
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&block());
    Ok(out)
}

/// Returns `text` without yonk's block; everything else is kept byte for byte,
/// except the blank separator line `install_block` added before the block.
fn remove_block(text: &str) -> String {
    match split_block(text) {
        Some((before, after)) => {
            let before = before.strip_suffix("\n\n").map_or(before, |b| {
                // Drop only the separator line, keep the previous newline.
                &before[..b.len() + 1]
            });
            format!("{before}{after}")
        }
        None => text.to_owned(),
    }
}

/// Whether TOML `text` defines the `merge-tools.yonk` table in any spelling yonk
/// can recognise: a `[merge-tools.yonk]` header (or a sub-table), a dotted
/// `merge-tools.yonk.*` key, or a `yonk` key under `[merge-tools]`.
pub(crate) fn defines_yonk_tool(text: &str) -> bool {
    let mut table = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_start_matches('[');
            let name: String = header
                .split(']')
                .next()
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
                .collect();
            if name == "merge-tools.yonk" || name.starts_with("merge-tools.yonk.") {
                return true;
            }
            table = name;
            continue;
        }
        let key: String = line
            .split('=')
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'')
            .collect();
        let full = if table.is_empty() {
            key
        } else {
            format!("{table}.{key}")
        };
        if full == "merge-tools.yonk" || full.starts_with("merge-tools.yonk.") {
            return true;
        }
    }
    false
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
            ("no trailing newline", "a = 1".into(), format!("a = 1\n\n{b}")),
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
        assert_eq!(remove_block(&format!("a = 1\n\n{b}")), "a = 1\n");
        assert_eq!(remove_block(&b), "");
        assert_eq!(
            remove_block("a\n# >>> yonk\nno end\n"),
            "a\n# >>> yonk\nno end\n"
        );
    }
}
