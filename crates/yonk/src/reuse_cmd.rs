//! `yonk reuse -- <command>`: run a CI command only if something it reads has
//! changed since it last passed.
//!
//! The first run is watched with `strace`: every file the command opens, looks
//! for or lists becomes an input of that pass ([`yonk_core::reuse`]). The next
//! run compares those inputs, and the environment, with what is there now. When
//! all are the same it prints one line and exits 0 without running anything.
//! No configuration, any language, any test runner.
//!
//! - Only passes are reused. A failure runs again, always.
//! - The command gets the caller's environment without the variables that
//!   differ in every CI run ([`PER_RUN`], [`PER_RUN_PREFIXES`]); all others are
//!   part of what must match.
//! - `--each <GLOB>` runs the command once per matching file (`{}` in the
//!   command), so that one changed test file doesn't rerun the others.
//! - `--recheck <PERCENT>` runs that share of reusable passes anyway. A failure
//!   there means a pass was wrong to reuse: it is reported and forgotten.
//! - Each run gets an empty temporary directory of its own.
//! - Where the command can't be watched (no `strace`, macOS, Windows) it simply
//!   runs.
//!
//! Lines about reuse go to stderr, so stdout stays the command's own.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::reuse::{self, trace, Files, Key, Lookup, Pass, Run, Scope, Store};

use crate::gitread::git;

/// Where passes are kept, instead of the repository's git directory.
const DIR_VAR: &str = "YONK_REUSE_DIR";

/// Variables with a new value in every run, or that only describe the shell.
/// The command doesn't get them, so it can't depend on them.
const PER_RUN: [&str; 14] = [
    "_",
    "OLDPWD",
    "SHLVL",
    "HOSTNAME",
    "INVOCATION_ID",
    "JOURNAL_STREAM",
    "SYSTEMD_EXEC_PID",
    "SSH_CLIENT",
    "SSH_CONNECTION",
    "SSH_TTY",
    "SSH_AUTH_SOCK",
    "TERM_SESSION_ID",
    "WINDOWID",
    DIR_VAR,
];

/// The same, by prefix: GitHub Actions, GitLab, Buildkite and CircleCI set
/// run ids, commit ids and tokens under these. `CI` itself stays.
const PER_RUN_PREFIXES: [&str; 7] = [
    "GITHUB_",
    "RUNNER_",
    "ACTIONS_",
    "CI_",
    "GITLAB_",
    "BUILDKITE_",
    "CIRCLE_",
];

/// Kept although a prefix matches: the same in every run, and test tools
/// change their output by it.
const NOT_PER_RUN: [&str; 1] = ["GITHUB_ACTIONS"];

#[derive(Args, Debug)]
pub struct ReuseArgs {
    /// Run once per file that matches this git glob, with `{}` in the command replaced by its path.
    #[arg(long, value_name = "GLOB")]
    pub each: Option<String>,
    /// With `--each`, how many to run at once.
    #[arg(long, short, value_name = "N", default_value_t = 1, requires = "each")]
    pub jobs: usize,
    /// A file or directory, relative to the current one, that only holds what is derived from the rest (a cache, build output): not an input, and may be left behind. Repeatable.
    #[arg(long, value_name = "PATH")]
    pub scratch: Vec<PathBuf>,
    /// A path, relative to the current directory, whose changes don't matter to the result. Repeatable.
    #[arg(long, value_name = "PATH")]
    pub ignore: Vec<PathBuf>,
    /// Give the command this variable although it changes in every CI run; its value must then match too. Repeatable.
    #[arg(long, value_name = "NAME")]
    pub env: Vec<String>,
    /// Reuse passes of a command that connects to other machines or services.
    #[arg(long)]
    pub allow_network: bool,
    /// Reuse passes from other checkouts of the repository, in other directories.
    #[arg(long)]
    pub any_dir: bool,
    /// Days until a pass is too old to reuse.
    #[arg(long, value_name = "DAYS", default_value_t = 7)]
    pub max_age: u64,
    /// Run this share of reusable passes anyway, to prove that reuse is right.
    #[arg(long, value_name = "PERCENT", default_value_t = 0, value_parser = clap::value_parser!(u8).range(0..=100))]
    pub recheck: u8,
    /// Where passes are kept (default: $YONK_REUSE_DIR, else the repository's git directory).
    #[arg(long, value_name = "DIR")]
    pub store: Option<PathBuf>,
    /// Print what reuse saved so far, and run nothing.
    #[arg(long, conflicts_with_all = ["command", "each"])]
    pub stats: bool,
    /// Set by the global `--dry-run`: say whether it would run.
    #[arg(skip)]
    pub dry_run: bool,
    /// The command and its arguments, after `--` (e.g. `-- npm test`).
    #[arg(required_unless_present = "stats", last = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

pub fn run(args: ReuseArgs) -> Result<ExitCode> {
    let ctx = Ctx::new(&args)?;
    if args.stats {
        print!("{}", stats(&ctx.log_path()));
        return Ok(ExitCode::SUCCESS);
    }
    match &args.each {
        None => {
            let done = ctx.one(&args.command, false)?;
            Ok(ExitCode::from(done.code))
        }
        Some(glob) => each(&ctx, glob),
    }
}

/// Everything that is the same for each command of one call.
struct Ctx<'a> {
    args: &'a ReuseArgs,
    cwd: PathBuf,
    scope: Scope,
    store: Store,
    env: BTreeMap<String, String>,
    commit: Option<String>,
    strace: Option<Strace>,
}

/// What became of one command.
struct Done {
    code: u8,
    reused: bool,
    /// Time not spent, or time spent.
    seconds: f64,
}

impl<'a> Ctx<'a> {
    fn new(args: &'a ReuseArgs) -> Result<Self> {
        let cwd = std::env::current_dir()
            .and_then(fs::canonicalize)
            .context("reading the current directory")?;
        let ask = |what: &[&str]| git(&cwd, what).ok().map(|s| s.trim_end().to_string());
        let root = ask(&["rev-parse", "--show-toplevel"]).map(PathBuf::from);
        let root = fs::canonicalize(root.as_ref().unwrap_or(&cwd)).unwrap_or_else(|_| cwd.clone());
        let store = match (&args.store, std::env::var_os(DIR_VAR)) {
            (Some(dir), _) => cwd.join(dir),
            (None, Some(dir)) if !dir.is_empty() => cwd.join(dir),
            _ => match ask(&["rev-parse", "--git-common-dir"]) {
                Some(dir) => cwd.join(dir).join("yonk/reuse"),
                None => bail!(
                    "not in a git repository: say where to keep passes with --store or ${DIR_VAR}"
                ),
            },
        };
        // A directory of its own, so that leaving it out of the inputs can't
        // leave out anything else.
        let store = store.join("yonk-reuse-v1");
        let from_here = |list: &[PathBuf]| -> Vec<PathBuf> {
            let abs = list.iter().map(|p| {
                let p = cwd.join(p);
                fs::canonicalize(&p).unwrap_or_else(|_| p.components().collect())
            });
            abs.map(|p| p.strip_prefix(&root).map(Path::to_path_buf).unwrap_or(p))
                .collect()
        };
        let scratch = from_here(&args.scratch);
        let mut ignore = from_here(&args.ignore);
        if scratch
            .iter()
            .chain(&ignore)
            .any(|p| root.starts_with(root.join(p)))
        {
            bail!("--scratch and --ignore can't cover the whole repository");
        }
        ignore.push(store.clone());
        let tracked = git(&root, &["ls-files", "-z"]).unwrap_or_default();
        let sources = reuse::source_dirs(tracked.split('\0').filter(|f| !f.is_empty()));
        let scope = Scope {
            sources,
            root,
            home: std::env::var_os("HOME").map(PathBuf::from),
            temp: fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir()),
            scratch,
            ignore,
        };
        Ok(Ctx {
            cwd: cwd.clone(),
            scope,
            store: Store::new(store),
            env: environment(std::env::vars_os(), &args.env, &cwd)?,
            commit: ask(&["rev-parse", "--short", "HEAD"]),
            strace: if args.stats || args.dry_run {
                None
            } else {
                Strace::find()
            },
            args,
        })
    }

    fn key(&self, command: &[String]) -> String {
        Key {
            command,
            dir: self.cwd.strip_prefix(&self.scope.root).unwrap_or(&self.cwd),
            root: (!self.args.any_dir).then_some(self.scope.root.as_path()),
            env: &self.env,
            scope: &self.scope,
            allow_network: self.args.allow_network,
        }
        .digest()
    }

    /// Reuse or run one command. `quiet`: hold its output back and print it in
    /// one piece at the end, for several at once.
    fn one(&self, command: &[String], quiet: bool) -> Result<Done> {
        let key = self.key(command);
        let now = reuse::seconds(SystemTime::now());
        let max_age = self.args.max_age.saturating_mul(86_400);
        let found = self
            .store
            .find(&key, &mut Files::new(&self.scope), now, max_age);
        let mut recheck = false;
        let why = match &found {
            Lookup::Holds(pass, _) => {
                let paths = pass.inputs.len();
                let commit = pass
                    .commit
                    .as_ref()
                    .map_or(String::new(), |c| format!(" at {c}"));
                let what = format!(
                    "passed {} ago{commit} in {}; none of the {paths} paths it used has changed",
                    age(now.saturating_sub(pass.at)),
                    duration(pass.seconds),
                );
                recheck = !self.args.dry_run && chosen(self.args.recheck);
                if !recheck {
                    let verb = if self.args.dry_run {
                        "would skip"
                    } else {
                        "skipped"
                    };
                    say(command, &format!("{verb}: {what}"));
                    if !self.args.dry_run {
                        self.log(command, "reused", pass.seconds, None);
                    }
                    return Ok(Done {
                        code: 0,
                        reused: true,
                        seconds: pass.seconds,
                    });
                }
                format!("rechecking: {what}")
            }
            Lookup::Changed(paths) => format!("changed since it passed: {}", reuse::some(paths)),
            Lookup::Expired => format!("its last pass is over {} days old", self.args.max_age),
            Lookup::Unknown => "no earlier pass of this command in this environment".to_string(),
        };
        if self.args.dry_run {
            say(command, &format!("would run: {why}"));
            return Ok(Done {
                code: 0,
                reused: false,
                seconds: 0.0,
            });
        }
        if !quiet {
            say(command, &format!("running: {why}"));
        }
        let (code, seconds, pass) = self.watch(command, quiet)?;
        if code != 0 {
            if recheck {
                self.store.forget(&key).context("forgetting a pass")?;
                say(
                    command,
                    "RECHECK FAILED: it had passed, nothing it read has changed, and now it fails. \
                     It is flaky, or depends on something Yonk can't see. Its passes are forgotten; \
                     please report it.",
                );
            }
            let event = if recheck { "recheck-failed" } else { "failed" };
            self.log(command, event, seconds, None);
        } else {
            let mut note = None;
            match pass {
                Ok(pass) => match self.store.add(&key, &pass) {
                    Ok(()) => {
                        if let Some(p) = pass.inputs.iter().find(|i| moves_with_commits(&i.path)) {
                            say(
                                command,
                                &format!(
                                    "it reads {}, so every new commit runs it again (--ignore .git if that doesn't matter)",
                                    p.path
                                ),
                            );
                        }
                    }
                    Err(e) => note = Some(format!("the pass could not be written: {e}")),
                },
                Err(why) => note = Some(why),
            }
            if let Some(why) = &note {
                say(
                    command,
                    &format!("passed, but will run again next time: {why}"),
                );
            }
            let event = if recheck { "rechecked" } else { "passed" };
            self.log(command, event, seconds, note);
        }
        Ok(Done {
            code,
            reused: false,
            seconds,
        })
    }

    /// Run the command, watched if possible: its exit code, how long it took,
    /// and the pass to keep or why there is none.
    fn watch(&self, command: &[String], quiet: bool) -> Result<(u8, f64, Result<Pass, String>)> {
        let looked = self.looked_for(&command[0])?;
        fs::create_dir_all(self.store.dir())
            .with_context(|| format!("creating {}", self.store.dir().display()))?;
        let log = Temp::new(self.store.dir())?;
        // Its own temporary directory: nothing earlier runs left there can
        // matter, and its name is no input. Falls back to the shared one.
        let temp = TempDir::new(&self.scope.temp);
        let mut cmd = match &self.strace {
            Some(s) => s.command(&log.0, command),
            None => {
                let mut c = Command::new(&command[0]);
                c.args(&command[1..]);
                c
            }
        };
        cmd.env_clear()
            .envs(&self.env)
            .envs(temp.as_ref().map(|t| ("TMPDIR", &t.0)))
            .current_dir(&self.cwd)
            .stdin(Stdio::null());
        // The file system's clock, which stamps files, not the system's: they
        // can differ by a few milliseconds.
        let started = fs::metadata(&log.0)
            .and_then(|m| m.modified())
            .context("reading the time")?;
        let clock = Instant::now();
        let status = if quiet {
            let out = cmd.output();
            out.map(|o| {
                show(command, &o);
                o.status
            })
        } else {
            cmd.status()
        }
        .with_context(|| format!("running `{}`", command[0]))?;
        let seconds = clock.elapsed().as_secs_f64();
        let code = crate::run_cmd::exit_code(status);
        if code != 0 {
            return Ok((code, seconds, Err("it failed".into())));
        }
        if self.strace.is_none() {
            let why = if cfg!(target_os = "linux") {
                "strace can't be used here, so what it reads is unknown (on Debian or Ubuntu: apt-get install strace)"
            } else {
                "what a command reads can only be watched on Linux"
            };
            return Ok((code, seconds, Err(why.into())));
        }
        let file = fs::File::open(&log.0).context("opening the trace")?;
        let mut trace = trace::parse(BufReader::with_capacity(1 << 20, file), &self.cwd)
            .context("reading the trace")?;
        let run = Run {
            started,
            seconds,
            commit: self.commit.clone(),
            allow_network: self.args.allow_network,
        };
        for path in looked {
            let missing = fs::symlink_metadata(&path).is_err();
            let access = trace.inputs.entry(path).or_default();
            access.missing |= missing;
        }
        let mut scope = self.scope.clone();
        scope.ignore.extend(temp.as_ref().map(|t| t.0.clone()));
        let pass = Pass::from_trace(&trace, &scope, &run).map_err(|r| r.to_string());
        Ok((code, seconds, pass))
    }

    /// Where the command's program was looked for, up to where it is: one that
    /// appears earlier in the PATH later on would run instead.
    fn looked_for(&self, program: &str) -> Result<Vec<PathBuf>> {
        if program.contains('/') {
            return Ok(Vec::new());
        }
        let mut seen = Vec::new();
        let path = self.env.get("PATH").map_or("", String::as_str);
        for dir in std::env::split_paths(path) {
            let at = self.cwd.join(dir).join(program);
            let found = at.is_file();
            seen.push(at);
            if found {
                return Ok(seen);
            }
        }
        // Without strace the system's own search still applies.
        if self.strace.is_none() {
            return Ok(seen);
        }
        bail!("`{program}` is not in the PATH")
    }

    fn log_path(&self) -> PathBuf {
        self.store.dir().join("log.jsonl")
    }

    /// Append to the log `--stats` reads. Losing a line is no reason to fail.
    fn log(&self, command: &[String], event: &str, seconds: f64, note: Option<String>) {
        let mut line = json!({
            "at": reuse::seconds(SystemTime::now()),
            "event": event,
            "seconds": (seconds * 1000.0).round() / 1000.0,
            "command": command.join(" "),
        });
        if let Some(note) = note {
            line["note"] = json!(note);
        }
        let _ = fs::create_dir_all(self.store.dir());
        let _ = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
            .and_then(|mut f| f.write_all(format!("{line}\n").as_bytes()));
    }
}

/// Run the command once per file, and fail if any of them fails.
fn each(ctx: &Ctx, glob: &str) -> Result<ExitCode> {
    let command = &ctx.args.command;
    if !command.iter().any(|a| a.contains("{}")) {
        bail!("--each needs `{{}}` in the command, where the file's path goes");
    }
    let spec = format!(":(glob){glob}");
    let listed = git(
        &ctx.cwd,
        &[
            "ls-files",
            "-z",
            "-c",
            "-o",
            "--exclude-standard",
            "--",
            &spec,
        ],
    )?;
    let mut files: Vec<&str> = listed
        .split('\0')
        .filter(|f| !f.is_empty() && ctx.cwd.join(f).is_file())
        .collect();
    files.sort_unstable();
    files.dedup();
    if files.is_empty() {
        // Passing because a glob is misspelled would hide every test.
        bail!("no file matches `{glob}`");
    }
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let jobs = ctx.args.jobs.clamp(1, files.len());
    std::thread::scope(|s| {
        for _ in 0..jobs {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    let one: Vec<String> = command.iter().map(|a| a.replace("{}", file)).collect();
                    let done = ctx.one(&one, jobs > 1);
                    if done.is_err() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if let Ok(mut r) = results.lock() {
                        r.push((*file, done));
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    let (mut ran, mut reused, mut saved, mut failed) = (0, 0, 0.0, Vec::new());
    for (file, done) in results {
        let done = done.with_context(|| file.to_string())?;
        if done.reused {
            reused += 1;
            saved += done.seconds;
        } else {
            ran += 1;
        }
        if done.code != 0 {
            failed.push(file.to_string());
        }
    }
    failed.sort();
    let (skip, run) = if ctx.args.dry_run {
        ("would skip", "would run")
    } else {
        ("skipped", "ran")
    };
    eprintln!(
        "yonk reuse: {skip} {reused} of {} files ({} saved), {run} {ran}, {} failed",
        files.len(),
        duration(saved),
        failed.len()
    );
    for f in &failed {
        eprintln!("  failed: {f}");
    }
    Ok(ExitCode::from(u8::from(!failed.is_empty())))
}

/// A line about reuse, on stderr.
fn say(command: &[String], what: &str) {
    let mut shown = command.join(" ");
    // Room for a long path: with --each it is what tells the lines apart.
    if let Some((cut, _)) = shown.char_indices().nth(300) {
        shown.truncate(cut);
        shown.push_str("...");
    }
    eprintln!("yonk reuse: `{shown}` {what}");
}

/// The held-back output of one of several commands.
fn show(command: &[String], out: &Output) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "=== {}", command.join(" "));
    let _ = stdout.write_all(&out.stdout);
    let _ = stdout.write_all(&out.stderr);
}

/// Whether an input inside `.git` is one that a new commit changes.
fn moves_with_commits(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(".git/") else {
        return false;
    };
    matches!(
        rest,
        "HEAD" | "index" | "logs/HEAD" | "packed-refs" | "ORIG_HEAD" | "FETCH_HEAD"
    ) || rest.starts_with("refs/")
}

/// The command's environment: the caller's, without what differs in every run.
fn environment(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    keep: &[String],
    cwd: &Path,
) -> Result<BTreeMap<String, String>> {
    let mut env = BTreeMap::new();
    for (name, value) in vars {
        let Some(name) = name.to_str() else { continue };
        let per_run = !NOT_PER_RUN.contains(&name)
            && (PER_RUN.contains(&name) || PER_RUN_PREFIXES.iter().any(|p| name.starts_with(p)));
        if per_run && !keep.iter().any(|k| k == name) {
            continue;
        }
        let value = value
            .to_str()
            .with_context(|| format!("the environment variable {name} is not UTF-8"))?;
        env.insert(name.to_string(), value.to_string());
    }
    env.insert("PWD".into(), cwd.to_string_lossy().into_owned());
    // `git status` would rewrite the index it reads.
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    Ok(env)
}

/// A working `strace`.
struct Strace {
    /// `--seccomp-bpf` makes only the watched calls slow; old versions and
    /// some containers don't have it.
    fast: bool,
}

impl Strace {
    fn find() -> Option<Strace> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        [true, false]
            .into_iter()
            .map(|fast| Strace { fast })
            .find(|s| {
                s.command(Path::new("/dev/null"), &["true".to_string()])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            })
    }

    fn command(&self, log: &Path, command: &[String]) -> Command {
        let mut c = Command::new("strace");
        c.args(["-f", "-q", "-y"]);
        if self.fast {
            c.arg("--seccomp-bpf");
        }
        // File reads through io_uring are no system calls and can't be seen.
        // Programs that would use it (Node, Bun) fall back when it's missing.
        c.args(["-e", "inject=io_uring_setup:error=ENOSYS"]);
        // Short strings: only data is cut, never paths.
        c.args(["-s", "0", "-e", "signal=none", "-e"])
            .arg(format!("trace={}", trace::SYSCALLS))
            .arg("-o")
            .arg(log)
            .arg("--")
            .args(command);
        c
    }
}

/// A file removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(dir: &Path) -> Result<Temp> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("trace-{}-{n}.tmp", std::process::id()));
        fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;
        Ok(Temp(path))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// A directory removed with its content when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(parent: &Path) -> Option<TempDir> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("yonk-reuse-{}-{n}", std::process::id()));
        // `create_dir` fails if it exists: never one that somebody else made.
        fs::create_dir(&path).ok()?;
        Some(TempDir(path))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// True for `percent` of the calls.
fn chosen(percent: u8) -> bool {
    use std::hash::{BuildHasher, Hasher};
    // The standard library's hasher is seeded at random.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos()),
    );
    h.finish() % 100 < u64::from(percent)
}

fn age(seconds: u64) -> String {
    match seconds {
        0..=119 => format!("{seconds} s"),
        120..=7199 => format!("{} min", seconds / 60),
        7200..=172_799 => format!("{} h", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

fn duration(seconds: f64) -> String {
    if seconds < 120.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{:.1} min", seconds / 60.0)
    }
}

/// The text of `--stats`, from the log.
fn stats(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let total = |events: &[&str]| {
        lines
            .iter()
            .filter(|l| l["event"].as_str().is_some_and(|e| events.contains(&e)))
            .fold((0u64, 0.0), |(n, s), l| {
                (n + 1, s + l["seconds"].as_f64().unwrap_or(0.0))
            })
    };
    let (reused, saved) = total(&["reused"]);
    let (ran, spent) = total(&["passed", "failed", "rechecked", "recheck-failed"]);
    if reused + ran == 0 {
        return "yonk reuse: nothing recorded yet\n".into();
    }
    let share = 100.0 * saved / (saved + spent).max(f64::MIN_POSITIVE);
    let mut out = format!(
        "skipped  {reused} runs  {}\nran      {ran} runs  {}\nsaved    {share:.0}% of the time\n",
        duration(saved),
        duration(spent)
    );
    let (right, _) = total(&["rechecked"]);
    let (wrong, _) = total(&["recheck-failed"]);
    if right + wrong > 0 {
        out.push_str(&format!(
            "rechecks {} reusable passes run again, {wrong} failed\n",
            right + wrong
        ));
    }
    let mut kept: BTreeMap<&str, (u64, &str)> = BTreeMap::new();
    for l in &lines {
        if let (Some(c), Some(n)) = (l["command"].as_str(), l["note"].as_str()) {
            let e = kept.entry(c).or_insert((0, n));
            *e = (e.0 + 1, n);
        }
    }
    for (command, (n, why)) in kept {
        out.push_str(&format!("not reusable ({n} runs): `{command}`: {why}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_drops_what_changes_in_every_run() {
        let vars = [
            ("CI", "true"),
            ("GITHUB_ACTIONS", "true"),
            ("GITHUB_SHA", "abc"),
            ("GITHUB_TOKEN", "secret"),
            ("RUNNER_TEMP", "/x"),
            ("CI_JOB_ID", "9"),
            ("PATH", "/bin"),
            ("SHLVL", "2"),
        ];
        let vars = || vars.iter().map(|(a, b)| (a.into(), b.into()));
        let env = environment(vars(), &[], Path::new("/w")).unwrap();
        let names: Vec<&str> = env.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            ["CI", "GITHUB_ACTIONS", "GIT_OPTIONAL_LOCKS", "PATH", "PWD"]
        );
        let env = environment(vars(), &["GITHUB_SHA".into()], Path::new("/w")).unwrap();
        assert_eq!(env["GITHUB_SHA"], "abc");
    }

    #[test]
    fn rechecks_are_all_or_none_at_the_ends() {
        assert!((0..200).all(|_| chosen(100)));
        assert!((0..200).all(|_| !chosen(0)));
    }

    #[test]
    fn commits_move_some_of_git() {
        for (path, moves) in [
            (".git/HEAD", true),
            (".git/refs/heads/main", true),
            (".git/config", false),
            (".git", false),
            ("src/HEAD", false),
        ] {
            assert_eq!(moves_with_commits(path), moves, "{path}");
        }
    }
}
