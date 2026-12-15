//! `yonk daemon`: keep the entity-to-test map warm so `yonk verify --list`
//! answers in milliseconds. Owned by bead `yonk-85m.5`.
//!
//! # How it works
//!
//! - One daemon per repository, listening on a Unix socket in the git common
//!   dir (`<common>/yonk/daemon.sock`), so every worktree of the repo shares
//!   it. The socket is created `0600`; requests for worktrees of another
//!   repository are refused.
//! - `yonk verify --list` resolves its root and base itself, then asks the
//!   daemon. The daemon runs the very same selection code as the cold path
//!   ([`crate::verify_cmd::plan`]), only with the map it keeps in memory, so
//!   answers match by construction. Anything unusual (no socket, a refused
//!   connection, a timeout, an error reply, a daemon from another `yonk`
//!   binary, `YONK_NO_DAEMON=1`) falls back to the cold run.
//! - Updates on file changes: before each answer the daemon takes a stat
//!   fingerprint of the worktree (every file the map can read: path, size,
//!   mtime, ctime, inode) plus `HEAD`. If it differs from the snapshot the
//!   warm map was built from (an edit, a new file, a branch switch), the map
//!   is rebuilt; the on-disk scan cache means only changed files are parsed.
//! - Racy snapshots are never trusted: if any file changed within
//!   [`RACY_WINDOW`] of the fingerprint, a same-size edit could share its
//!   mtime, so the map is used for that answer but not kept.
//! - The daemon exits after `--idle-timeout` seconds without a request, on
//!   `yonk daemon --stop`, or when its socket file is removed or replaced.
//!
//! Wire format: one JSON object per line each way (`{"op":"list","root":..,
//! "base":..}`, `{"op":"ping"}`, `{"op":"stop"}`). Local IPC only.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::verify::TestMap;

#[derive(Args, Debug)]
pub struct DaemonArgs {
    /// Stop the daemon of this repository.
    #[arg(long, conflicts_with_all = ["status", "detach"])]
    pub stop: bool,
    /// Report whether a daemon is running for this repository (exit 1 if not).
    #[arg(long, conflicts_with = "detach")]
    pub status: bool,
    /// Start in the background and return once it answers.
    #[arg(long)]
    pub detach: bool,
    /// Exit after this many seconds without a request (0: never).
    #[arg(long, default_value_t = 1800)]
    pub idle_timeout: u64,
}

/// Set to a non-empty value other than `0` to make `yonk verify` ignore the daemon.
pub const NO_DAEMON_ENV: &str = "YONK_NO_DAEMON";

/// Files changed this close to a fingerprint make the snapshot untrusted:
/// a later same-size edit in the same timestamp tick would look unchanged.
/// Two seconds covers filesystems with coarse timestamps.
pub(crate) const RACY_WINDOW: Duration = Duration::from_secs(2);

/// Directories the map never walks. Mirrors `SKIP_DIRS` in
/// `yonk_core::verify` (plus hidden directories): skipping a directory the
/// map does walk would hide changes, so keep the two in step.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "vendor",
    "dist",
    "build",
    "out",
    "coverage",
    "__pycache__",
    "venv",
    "site-packages",
];

/// Largest request or reply line accepted.
const MAX_LINE: u64 = 4 * 1024 * 1024;

/// The socket of the daemon serving the repo whose common git dir is `common`.
pub(crate) fn socket_path(common: &Path) -> PathBuf {
    common.join("yonk").join("daemon.sock")
}

// ---------------------------------------------------------------------------
// The warm map (used by `verify_cmd::plan` in every process).

/// A map and the worktree fingerprint it was built from.
struct Warm {
    fingerprint: u64,
    map: Arc<TestMap>,
}

/// Warm maps by canonical worktree root. Set only inside the daemon; every
/// other process builds the map cold.
static WARM: OnceLock<Mutex<HashMap<PathBuf, Warm>>> = OnceLock::new();

thread_local! {
    /// Whether this thread's last [`test_map`] call reused a warm map.
    static LAST_REUSED: Cell<bool> = const { Cell::new(false) };
}

/// The entity-to-test map for the worktree at `root`: the warm one inside
/// the daemon when the worktree hasn't changed since it was built, else a
/// fresh build (through the on-disk scan cache).
pub(crate) fn test_map(root: &Path) -> io::Result<Arc<TestMap>> {
    LAST_REUSED.with(|c| c.set(false));
    let Some(warm) = WARM.get() else {
        return TestMap::build_cached(root).map(Arc::new);
    };
    let key = root.canonicalize()?;
    let snap = snapshot(&key)?;
    let mut maps = warm.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = maps.get(&key) {
        if !snap.racy && w.fingerprint == snap.fingerprint {
            LAST_REUSED.with(|c| c.set(true));
            return Ok(Arc::clone(&w.map));
        }
    }
    let map = Arc::new(TestMap::build_cached(&key)?);
    if snap.racy {
        maps.remove(&key);
    } else {
        maps.insert(
            key,
            Warm {
                fingerprint: snap.fingerprint,
                map: Arc::clone(&map),
            },
        );
    }
    Ok(map)
}

/// A worktree fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub fingerprint: u64,
    /// Some file changed within [`RACY_WINDOW`] of the snapshot.
    pub racy: bool,
}

/// Fingerprint every file the map could read under `root`, plus `HEAD`.
pub(crate) fn snapshot(root: &Path) -> io::Result<Snapshot> {
    let start = SystemTime::now();
    let mut entries: Vec<(String, u64, i128, i128, u64)> = Vec::new();
    let mut newest = SystemTime::UNIX_EPOCH;
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let listing = match std::fs::read_dir(&dir) {
            Ok(l) => l,
            Err(e) if rel.is_empty() => return Err(e),
            // An unreadable directory is unreadable to the map too; record it
            // so it becoming readable changes the fingerprint.
            Err(_) => {
                entries.push((format!("{rel}/!"), 0, 0, 0, 0));
                continue;
            }
        };
        for entry in listing.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(meta) = entry.metadata() else {
                entries.push((child, 0, 0, 0, 0));
                continue;
            };
            if meta.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((entry.path(), child));
                }
                continue;
            }
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let (ctime, ino) = change_time(&meta);
            // Racy only by mtime: ctime is in the fingerprint, and a later
            // edit always moves mtime past a backdated one.
            newest = newest.max(mtime);
            entries.push((child, meta.len(), nanos(mtime), nanos(ctime), ino));
        }
    }
    entries.sort_unstable();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut h);
    head(root).hash(&mut h);
    let racy = newest
        .checked_add(RACY_WINDOW)
        .map_or(true, |limit| limit >= start);
    Ok(Snapshot {
        fingerprint: h.finish(),
        racy,
    })
}

fn nanos(t: SystemTime) -> i128 {
    match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

#[cfg(unix)]
fn change_time(meta: &std::fs::Metadata) -> (SystemTime, u64) {
    use std::os::unix::fs::MetadataExt;
    let ctime = u64::try_from(meta.ctime())
        .ok()
        .and_then(|s| {
            let ns = u32::try_from(meta.ctime_nsec()).unwrap_or(0);
            SystemTime::UNIX_EPOCH.checked_add(Duration::new(s, ns))
        })
        .unwrap_or(SystemTime::UNIX_EPOCH);
    (ctime, meta.ino())
}

#[cfg(not(unix))]
fn change_time(_meta: &std::fs::Metadata) -> (SystemTime, u64) {
    (SystemTime::UNIX_EPOCH, 0)
}

/// `HEAD`'s commit and symbolic name, or empty strings.
fn head(root: &Path) -> (String, String) {
    let run = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    (
        run(&["rev-parse", "--verify", "--quiet", "HEAD"]),
        run(&["symbolic-ref", "--quiet", "HEAD"]),
    )
}

/// Identifies the running `yonk` binary (path, size, mtime), so a client
/// never takes answers from a daemon built from other code.
fn exe_id() -> Option<String> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let meta = std::fs::metadata(&exe).ok()?;
    let mtime = nanos(meta.modified().ok()?);
    Some(format!("{}:{}:{mtime}", exe.display(), meta.len()))
}

/// Whether `s` looks like a commit id (so it can't smuggle a git option).
fn is_commit_id(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The canonical common git dir of the repo `dir` is in.
fn common_dir(dir: &Path) -> Option<PathBuf> {
    yonk_core::stats::find_git_common_dir(dir, None, None)?
        .canonicalize()
        .ok()
}

fn no_daemon() -> bool {
    std::env::var(NO_DAEMON_ENV).is_ok_and(|v| !v.is_empty() && v != "0")
}

// ---------------------------------------------------------------------------
// Client (`yonk verify --list`).

/// Answer `yonk verify --list` for worktree `root` against commit `base`
/// through a running daemon: prints the answer and returns the history ids
/// to check for flakiness, exactly as the cold path checks them: the listed
/// test ids, then the per-function ids of Go `-run` commands (the caller
/// adds its flaky warnings and the closing line). `None` when there is no
/// usable daemon; the caller then runs cold.
pub(crate) fn try_list(root: &Path, base: &str) -> Option<Vec<String>> {
    if no_daemon() {
        return None;
    }
    let my_exe = exe_id()?;
    let common = common_dir(root)?;
    let reply = imp::request(
        &socket_path(&common),
        &json!({ "op": "list", "root": root, "base": base }),
        Duration::from_secs(120),
    )
    .ok()?;
    if reply["ok"] != true || reply["exe"].as_str() != Some(my_exe.as_str()) {
        return None;
    }
    let ids: Vec<&str> = reply["ids"]
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let func_ids: Vec<&str> = reply["func_ids"]
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<_>>()?;
    let summary = reply["summary"].as_str()?;
    for id in &ids {
        println!("{id}");
    }
    eprintln!("{summary}");
    eprintln!(
        "yonk verify: answered by yonk daemon (map {})",
        if reply["reused"] == true {
            "reused"
        } else {
            "rebuilt"
        }
    );
    Some(
        ids.into_iter()
            .chain(func_ids)
            .map(str::to_string)
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Server side and the `yonk daemon` command.

/// What the daemon answers to one request.
fn respond(req: &Value, common: &Path, exe: &str) -> Value {
    let result = match req["op"].as_str() {
        Some("ping") => Ok(json!({ "pid": std::process::id() })),
        Some("list") => list(req, common),
        Some(op) => Err(anyhow::anyhow!("unknown op {op:?}")),
        None => Err(anyhow::anyhow!("request has no op")),
    };
    match result {
        Ok(mut v) => {
            v["ok"] = json!(true);
            v["exe"] = json!(exe);
            v
        }
        Err(e) => json!({ "ok": false, "exe": exe, "error": format!("{e:#}") }),
    }
}

/// The `--list` answer for one request, computed exactly as the cold path does.
fn list(req: &Value, common: &Path) -> Result<Value> {
    let (Some(root), Some(base)) = (req["root"].as_str(), req["base"].as_str()) else {
        bail!("list needs root and base");
    };
    if !is_commit_id(base) {
        bail!("base must be a commit id");
    }
    let root = PathBuf::from(root);
    if !root.is_absolute() || common_dir(&root).as_deref() != Some(common) {
        bail!(
            "{} is not a worktree of this daemon's repository",
            root.display()
        );
    }
    let plan = crate::verify_cmd::plan(&root, base)?;
    let reused = LAST_REUSED.with(Cell::get);
    let ids: BTreeSet<String> = plan
        .tests
        .iter()
        .map(|t| crate::verify_cmd::test_id(&root, t))
        .collect();
    // The per-function ids of Go `-run` commands (bead `yonk-6z6q`), so the
    // client's flaky lookup matches the cold path's.
    let func_ids = crate::verify_cmd::go_function_ids(&root, &plan);
    Ok(json!({
        "ids": ids,
        "func_ids": func_ids,
        "summary": crate::verify_cmd::summary(&plan),
        "reused": reused,
    }))
}

pub fn run(args: DaemonArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading current directory")?;
    let common = common_dir(&cwd).context("not inside a git repository")?;
    let sock = socket_path(&common);
    if args.stop {
        return Ok(
            match imp::request(&sock, &json!({"op": "stop"}), Duration::from_secs(5)) {
                Ok(_) => {
                    eprintln!("yonk daemon: stopped");
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    eprintln!("yonk daemon: not running");
                    ExitCode::SUCCESS
                }
            },
        );
    }
    if args.status {
        return Ok(
            match imp::request(&sock, &json!({"op": "ping"}), Duration::from_secs(5)) {
                Ok(reply) if reply["ok"] == true => {
                    println!(
                        "yonk daemon: running (pid {}) at {}",
                        reply["pid"],
                        sock.display()
                    );
                    ExitCode::SUCCESS
                }
                _ => {
                    println!("yonk daemon: not running");
                    ExitCode::from(1)
                }
            },
        );
    }
    if args.detach {
        return imp::detach(&cwd, &sock, args.idle_timeout);
    }
    let idle = (args.idle_timeout > 0).then(|| Duration::from_secs(args.idle_timeout));
    imp::serve(&cwd, &common, &sock, idle)
}

#[cfg(unix)]
mod imp {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, ExitCode, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use anyhow::{bail, Context, Result};
    use serde_json::Value;

    use super::{exe_id, respond, test_map, MAX_LINE, WARM};

    /// Send one request and read one reply.
    pub(crate) fn request(sock: &Path, req: &Value, timeout: Duration) -> Result<Value> {
        let mut stream = UnixStream::connect(sock)?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.set_read_timeout(Some(timeout))?;
        let mut line = serde_json::to_vec(req)?;
        line.push(b'\n');
        stream.write_all(&line)?;
        stream.flush()?;
        let mut reply = String::new();
        BufReader::new(stream.take(MAX_LINE)).read_line(&mut reply)?;
        Ok(serde_json::from_str(&reply)?)
    }

    /// Start a daemon in the background and wait until it answers.
    pub(crate) fn detach(cwd: &Path, sock: &Path, idle: u64) -> Result<ExitCode> {
        if request(
            sock,
            &serde_json::json!({"op": "ping"}),
            Duration::from_secs(5),
        )
        .is_ok()
        {
            eprintln!("yonk daemon: already running at {}", sock.display());
            return Ok(ExitCode::SUCCESS);
        }
        let exe = std::env::current_exe().context("finding the yonk binary")?;
        let mut child = Command::new(exe)
            .args(["daemon", "--idle-timeout", &idle.to_string()])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .context("starting the daemon")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Ok(reply) = request(
                sock,
                &serde_json::json!({"op": "ping"}),
                Duration::from_secs(5),
            ) {
                eprintln!(
                    "yonk daemon: started (pid {}) at {}",
                    reply["pid"],
                    sock.display()
                );
                return Ok(ExitCode::SUCCESS);
            }
            if let Ok(Some(status)) = child.try_wait() {
                bail!("the daemon exited early ({status})");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("the daemon did not answer within 10s")
    }

    /// Serve requests until stopped, idle, or the socket goes away.
    pub(crate) fn serve(
        cwd: &Path,
        common: &Path,
        sock: &Path,
        idle: Option<Duration>,
    ) -> Result<ExitCode> {
        let dir = sock.parent().context("socket path has no parent")?;
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        if UnixStream::connect(sock).is_ok() {
            bail!("a yonk daemon is already running at {}", sock.display());
        }
        // A leftover socket from a daemon that died.
        let _ = std::fs::remove_file(sock);
        let listener =
            UnixListener::bind(sock).with_context(|| format!("binding {}", sock.display()))?;
        std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting {}", sock.display()))?;
        let ident = std::fs::metadata(sock).map(|m| (m.dev(), m.ino()))?;
        let _ = WARM.set(Mutex::new(Default::default()));
        let exe: Arc<str> = exe_id().unwrap_or_default().into();
        let common: Arc<Path> = common.into();
        let last = Arc::new(Mutex::new(Instant::now()));
        eprintln!("yonk daemon: listening on {}", sock.display());

        // Warm up on the worktree we were started in.
        if let Ok(out) = Command::new("git")
            .args(["rev-parse", "--show-toplevel"])
            .current_dir(cwd)
            .output()
        {
            let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() && !root.is_empty() {
                std::thread::spawn(move || {
                    let _ = test_map(Path::new(&root));
                });
            }
        }

        // Watchdog: idle timeout, and exit if the socket is removed or replaced.
        {
            let last = Arc::clone(&last);
            let sock = sock.to_path_buf();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(500));
                let same = std::fs::metadata(&sock)
                    .map(|m| (m.dev(), m.ino()) == ident)
                    .unwrap_or(false);
                if !same {
                    std::process::exit(0);
                }
                let since = last.lock().map(|l| l.elapsed()).unwrap_or_default();
                if idle.is_some_and(|idle| since >= idle) {
                    let _ = std::fs::remove_file(&sock);
                    std::process::exit(0);
                }
            });
        }

        for conn in listener.incoming() {
            let Ok(stream) = conn else { continue };
            if let Ok(mut l) = last.lock() {
                *l = Instant::now();
            }
            let (exe, common, last) = (Arc::clone(&exe), Arc::clone(&common), Arc::clone(&last));
            let sock = sock.to_path_buf();
            std::thread::spawn(move || {
                let stop = handle(stream, &common, &exe);
                if let Ok(mut l) = last.lock() {
                    *l = Instant::now();
                }
                if stop {
                    let _ = std::fs::remove_file(&sock);
                    std::process::exit(0);
                }
            });
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Answer one connection. Returns whether the daemon should stop.
    fn handle(stream: UnixStream, common: &Path, exe: &str) -> bool {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let Ok(mut writer) = stream.try_clone() else {
            return false;
        };
        let mut line = String::new();
        if BufReader::new(stream.take(MAX_LINE))
            .read_line(&mut line)
            .is_err()
        {
            return false;
        }
        let (reply, stop) = match serde_json::from_str::<Value>(&line) {
            Ok(req) if req["op"] == "stop" => (
                serde_json::json!({ "ok": true, "exe": exe, "stopping": true }),
                true,
            ),
            Ok(req) => (respond(&req, common, exe), false),
            Err(e) => (
                serde_json::json!({ "ok": false, "exe": exe, "error": format!("bad request: {e}") }),
                false,
            ),
        };
        if let Ok(mut out) = serde_json::to_vec(&reply) {
            out.push(b'\n');
            let _ = writer.write_all(&out);
            let _ = writer.flush();
        }
        stop
    }
}

#[cfg(not(unix))]
mod imp {
    use std::path::Path;
    use std::process::ExitCode;
    use std::time::Duration;

    use anyhow::{bail, Result};
    use serde_json::Value;

    pub(crate) fn request(_sock: &Path, _req: &Value, _timeout: Duration) -> Result<Value> {
        bail!("yonk daemon needs Unix domain sockets")
    }

    pub(crate) fn detach(_cwd: &Path, _sock: &Path, _idle: u64) -> Result<ExitCode> {
        bail!("yonk daemon needs Unix domain sockets")
    }

    pub(crate) fn serve(
        _cwd: &Path,
        _common: &Path,
        _sock: &Path,
        _idle: Option<std::time::Duration>,
    ) -> Result<ExitCode> {
        bail!("yonk daemon needs Unix domain sockets")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yonk-daemon-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Set every file's mtime under `dir` well into the past.
    fn backdate(dir: &Path) {
        let past = SystemTime::now() - Duration::from_secs(3600);
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                backdate(&path);
            } else {
                let f = std::fs::File::options().write(true).open(&path).unwrap();
                f.set_modified(past).unwrap();
            }
        }
    }

    #[test]
    fn commit_ids_only() {
        for (s, want) in [
            ("abc123", true),
            ("0123456789abcdef0123456789abcdef01234567", true),
            ("abc", false),
            ("--output=/tmp/x", false),
            ("HEAD", false),
            ("", false),
        ] {
            assert_eq!(is_commit_id(s), want, "{s}");
        }
    }

    #[test]
    fn fingerprint_tracks_files_the_map_reads() {
        let dir = tmp("fp");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::create_dir_all(dir.join(".cache")).unwrap();
        std::fs::write(dir.join("src/a.ts"), "export const a = 1;\n").unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        backdate(&dir);
        let first = snapshot(&dir).unwrap();
        assert!(!first.racy);
        assert_eq!(snapshot(&dir).unwrap(), first);

        // Skipped directories don't count.
        std::fs::write(dir.join("node_modules/x/i.js"), "x").unwrap();
        std::fs::write(dir.join(".cache/y.ts"), "y").unwrap();
        assert_eq!(snapshot(&dir).unwrap().fingerprint, first.fingerprint);

        // A same-size edit is seen (and is racy right after it).
        std::fs::write(dir.join("src/a.ts"), "export const a = 2;\n").unwrap();
        let edited = snapshot(&dir).unwrap();
        assert_ne!(edited.fingerprint, first.fingerprint);
        assert!(edited.racy);

        // Config files count too, as do new and removed files.
        backdate(&dir);
        let settled = snapshot(&dir).unwrap();
        assert!(!settled.racy);
        std::fs::write(dir.join("src/b.py"), "x = 1\n").unwrap();
        assert_ne!(snapshot(&dir).unwrap().fingerprint, settled.fingerprint);
        std::fs::remove_file(dir.join("src/b.py")).unwrap();
        std::fs::write(dir.join("package.json"), "{\"jest\":1}").unwrap();
        assert_ne!(snapshot(&dir).unwrap().fingerprint, settled.fingerprint);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_requests_get_errors_not_panics() {
        let common = Path::new("/nonexistent/.git");
        for req in [
            json!({}),
            json!({"op": "nope"}),
            json!({"op": "list"}),
            json!({"op": "list", "root": "/tmp", "base": "--evil"}),
            json!({"op": "list", "root": "rel", "base": "abcdef"}),
            json!({"op": "list", "root": "/", "base": "abcdef"}),
        ] {
            let reply = respond(&req, common, "exe");
            assert_eq!(reply["ok"], false, "{req}");
            assert!(reply["error"].is_string(), "{req}");
        }
        let ping = respond(&json!({"op": "ping"}), common, "exe");
        assert_eq!(ping["ok"], true);
        assert_eq!(ping["exe"], "exe");
    }
}
