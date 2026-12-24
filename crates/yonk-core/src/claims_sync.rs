//! Share the claim board across machines through a Git ref. Bead yonk-5we.4.
//!
//! The local board ([`crate::claims::Board`]) only reaches the worktrees of
//! one clone. To let teammates and cloud agents see each other's claims with
//! no server, [`sync`] publishes the union of every clone's live claims as a
//! single `claims.json` blob in a commit on [`CLAIMS_REF`]
//! (`refs/yonk/claims`) on a Git remote:
//!
//! 1. Fetch the ref (a missing ref is an empty board).
//! 2. Merge: remote claims plus this clone's live local claims, keyed by
//!    entity (`path`, `symbol`) and agent; the copy that lives longest wins
//!    and expired claims drop out. Claims this clone pushed earlier and has
//!    since released are removed.
//! 3. If the merged board differs from the remote one, push a new
//!    parentless commit with `--force-with-lease` on the fetched commit.
//!    A concurrent push makes the lease fail; we fetch again, re-merge and
//!    retry (up to [`SyncOptions::max_attempts`]).
//!
//! The merged remote view is cached in `claims.remote.json` next to the
//! local board, so [`who_synced`] still shows teammates' claims (those not
//! yet expired) when the remote cannot be reached. Sync failures never stop
//! local work: [`sync_or_local`] and [`who_synced`] fall back to local plus
//! cached claims and return a warning instead of an error. A remote that does
//! not answer is such a failure too: the network calls of one sync share
//! [`SyncOptions::network_timeout`].
//!
//! The local board file itself is never modified here: remote claims are
//! only ever read from the cache, so a teammate's claim can't be pushed back
//! by this clone after the teammate released it.

use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::claims::{Board, Claim, ClaimError, Intent, Target};

/// The ref on the remote that holds the shared board.
pub const CLAIMS_REF: &str = "refs/yonk/claims";
/// File name of the board inside the ref's tree.
const BLOB_NAME: &str = "claims.json";
/// Default number of fetch-merge-push rounds before giving up.
pub const DEFAULT_MAX_ATTEMPTS: u32 = 5;
/// Default limit on the network time of one sync.
pub const DEFAULT_NETWORK_TIMEOUT: Duration = Duration::from_secs(5);
/// Bytes kept from each pipe of a network call; the rest is read and dropped.
const MAX_CAPTURE: usize = 64 * 1024;
/// How long to wait for the pipes to close once a network call has exited.
const PIPE_GRACE: Duration = Duration::from_millis(500);
/// How long a timed-out git gets to remove its lock files before it is killed.
const TERM_GRACE: Duration = Duration::from_millis(100);

/// Errors from syncing claims with a remote.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Claims(#[from] ClaimError),
    #[error("could not run git: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },
    /// The sync used up its [`SyncOptions::network_timeout`] (`after`) during
    /// this call. A push may still have reached the remote.
    #[error("git {args} timed out after {after:?}")]
    Timeout { args: String, after: Duration },
    #[error("claims on {CLAIMS_REF} are not valid JSON: {0}")]
    CorruptRemote(#[source] serde_json::Error),
    #[error("claim sync state {path}: {source}")]
    State {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("pushing {CLAIMS_REF} was rejected {0} time(s) by concurrent updates")]
    PushRejected(u32),
}

/// Where and how to sync.
#[derive(Debug, Clone)]
pub struct SyncOptions {
    /// Any directory inside the clone (git runs with `-C repo`).
    pub repo: PathBuf,
    /// Remote name or URL, e.g. `origin`.
    pub remote: String,
    /// Fetch-merge-push rounds before giving up on a contended ref. At least 1.
    pub max_attempts: u32,
    /// Total time one sync may spend in network calls (fetch, ls-remote and
    /// push), retries included. Local git calls don't count.
    pub network_timeout: Duration,
}

impl SyncOptions {
    pub fn new(repo: impl Into<PathBuf>, remote: impl Into<String>) -> Self {
        SyncOptions {
            repo: repo.into(),
            remote: remote.into(),
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            network_timeout: DEFAULT_NETWORK_TIMEOUT,
        }
    }
}

/// Result of a successful [`sync`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncReport {
    /// Live claims on the remote after the sync (every clone's, this one's included).
    pub claims: Vec<Claim>,
    /// Whether a new board was pushed (false when the remote was already up to date).
    pub pushed: bool,
    /// Fetch-merge-push rounds used; more than 1 means a concurrent push was retried.
    pub attempts: u32,
}

/// What `who --sync` shows: never fails, falls back to local claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncView {
    /// Live claims: local plus remote (or local plus the cached remote view
    /// when the sync failed).
    pub claims: Vec<Claim>,
    /// Set when the sync failed and `claims` may be stale or incomplete.
    pub warning: Option<String>,
    /// The sync result, when it succeeded.
    pub report: Option<SyncReport>,
}

/// The JSON stored in the ref and in the local cache files.
#[derive(Debug, Default, Serialize, Deserialize)]
struct SharedBoard {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    claims: Vec<Claim>,
}

type Key = (String, Option<String>, String);

fn key(c: &Claim) -> Key {
    (c.path.clone(), c.symbol.clone(), c.agent.clone())
}

/// How exclusive an intent is. On an exact tie the most exclusive plan is
/// kept, so that a tie never hides a conflict.
fn intent_rank(intent: Intent) -> u8 {
    match intent {
        Intent::Read => 0,
        Intent::Extend => 1,
        Intent::Remove => 2,
        Intent::Replace => 3,
    }
}

/// Which claim of one key wins a merge: the greatest rank. With the key it
/// covers every field of [`Claim`], so claims of equal rank are equal. The
/// TTL still counts, because `expires_at` saturates.
fn rank(c: &Claim) -> (u64, u64, u8, &str, u64) {
    (
        c.expires_at(),
        c.created_at,
        intent_rank(c.intent),
        &c.branch,
        c.ttl_secs,
    )
}

/// Merge claim sets by entity and TTL: one claim per (path, symbol, agent),
/// the one that expires last; expired claims are dropped. Ties go to the
/// claim created last, then to the most exclusive intent (replace, remove,
/// extend, read), then to the greatest branch name, then to the longest TTL,
/// so the order of the sets, and of the claims in them, never matters. The
/// result is sorted by path, symbol, agent.
pub fn merge_claims<'a>(sets: impl IntoIterator<Item = &'a [Claim]>, now: u64) -> Vec<Claim> {
    let mut best: BTreeMap<Key, &Claim> = BTreeMap::new();
    for c in sets.into_iter().flatten() {
        if c.is_expired(now) {
            continue;
        }
        best.entry(key(c))
            .and_modify(|cur| {
                if rank(c) > rank(cur) {
                    *cur = c;
                }
            })
            .or_insert(c);
    }
    best.into_values().cloned().collect()
}

/// Live claims by agents other than `agent` that clash with a plan to
/// replace any of `targets`. See [`conflicts_with_intent`].
pub fn conflicts(claims: &[Claim], agent: &str, targets: &[Target]) -> Vec<Claim> {
    conflicts_with_intent(claims, agent, targets, Intent::Replace)
}

/// Live claims by agents other than `agent` that overlap any of `targets`
/// with an intent that clashes with `intent` ([`Intent::clashes_with`]).
/// Use on a [`SyncView`]'s claims before claiming with `--sync`.
pub fn conflicts_with_intent(
    claims: &[Claim],
    agent: &str,
    targets: &[Target],
    intent: Intent,
) -> Vec<Claim> {
    claims
        .iter()
        .filter(|c| c.agent != agent && c.clashes(targets, intent))
        .cloned()
        .collect()
}

/// Fetch the shared board, merge this clone's live claims into it and push
/// the result, retrying when a concurrent push wins the race.
pub fn sync(board: &Board, opts: &SyncOptions, now: u64) -> Result<SyncReport, SyncError> {
    sync_with_hook(board, opts, now, &mut |_| {})
}

/// [`sync`], but never an error: on failure returns local claims plus the
/// cached remote view, with a warning.
pub fn sync_or_local(board: &Board, opts: &SyncOptions, now: u64) -> Result<SyncView, ClaimError> {
    who_synced(board, opts, None, now)
}

/// Live claims across machines, optionally only those overlapping `filter`.
/// Syncs first; when that fails (offline, no such remote, rejected push,
/// corrupt remote), falls back to local claims plus the cached remote view
/// and sets [`SyncView::warning`]. Errors only if the local board itself is
/// unreadable.
pub fn who_synced(
    board: &Board,
    opts: &SyncOptions,
    filter: Option<&Target>,
    now: u64,
) -> Result<SyncView, ClaimError> {
    let local = board.who(None, now)?;
    let (merged, warning, report) = match sync(board, opts, now) {
        Ok(report) => (
            merge_claims([local.as_slice(), report.claims.as_slice()], now),
            None,
            Some(report),
        ),
        Err(e) => {
            let cached = cached_remote(board, now);
            (
                merge_claims([local.as_slice(), cached.as_slice()], now),
                Some(format!(
                    "claims sync with {} failed, showing local claims{}: {e}",
                    opts.remote,
                    if cached.is_empty() {
                        ""
                    } else {
                        " and the last synced remote claims"
                    }
                )),
                None,
            )
        }
    };
    let claims = merged
        .into_iter()
        .filter(|c| filter.map_or(true, |t| c.target().overlaps(t)))
        .collect();
    Ok(SyncView {
        claims,
        warning,
        report,
    })
}

/// Live claims from the last successful sync (empty if never synced or the
/// cache is unreadable).
pub fn cached_remote(board: &Board, now: u64) -> Vec<Claim> {
    let mut claims = read_state(&state_path(board, "remote")).unwrap_or_default();
    claims.retain(|c| !c.is_expired(now));
    claims
}

fn sync_with_hook(
    board: &Board,
    opts: &SyncOptions,
    now: u64,
    before_push: &mut dyn FnMut(u32),
) -> Result<SyncReport, SyncError> {
    let local = board.who(None, now)?;
    let pushed_path = state_path(board, "pushed");
    let remote_path = state_path(board, "remote");
    // Claims this clone contributed last time; those gone from the local
    // board since then were released (or refreshed) and must leave the ref.
    let prev_pushed = read_state(&pushed_path).unwrap_or_default();
    let released: Vec<&Claim> = prev_pushed.iter().filter(|c| !local.contains(c)).collect();

    let mut budget = Budget::new(opts.network_timeout);
    let attempts = opts.max_attempts.max(1);
    for attempt in 1..=attempts {
        let fetched = fetch(opts, &mut budget)?;
        let raw = match &fetched {
            Some(oid) => read_board(&opts.repo, oid)?,
            None => Vec::new(),
        };
        let kept: Vec<Claim> = raw
            .iter()
            .filter(|c| !released.contains(c))
            .cloned()
            .collect();
        let merged = merge_claims([kept.as_slice(), local.as_slice()], now);

        // Push whenever the stored board differs from the merged one: new or
        // refreshed local claims, releases, or expired claims to prune.
        if raw == merged {
            write_state(&remote_path, &merged)?;
            write_state(&pushed_path, &local)?;
            return Ok(SyncReport {
                claims: merged,
                pushed: false,
                attempts: attempt,
            });
        }

        before_push(attempt);
        let commit = write_commit(&opts.repo, &merged)?;
        if push(opts, &commit, fetched.as_deref(), &mut budget)? {
            write_state(&remote_path, &merged)?;
            write_state(&pushed_path, &local)?;
            return Ok(SyncReport {
                claims: merged,
                pushed: true,
                attempts: attempt,
            });
        }
        if attempt < attempts {
            std::thread::sleep(Duration::from_millis(20u64 << attempt.min(6)));
        }
    }
    Err(SyncError::PushRejected(attempts))
}

/// Local tracking ref the remote board is fetched into.
fn tracking_ref(remote: &str) -> String {
    let safe: String = remote
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("refs/yonk/remotes/{safe}/claims")
}

/// Fetch the remote board; `None` when the remote has no claims ref yet.
fn fetch(opts: &SyncOptions, budget: &mut Budget) -> Result<Option<String>, SyncError> {
    let tracking = tracking_ref(&opts.remote);
    let refspec = format!("+{CLAIMS_REF}:{tracking}");
    let out = git_network(
        &opts.repo,
        &["fetch", "--no-tags", "--quiet", &opts.remote, &refspec],
        budget,
    )?;
    if out.status.success() {
        let oid = git_ok(
            &opts.repo,
            &["rev-parse", "--verify", "--quiet", &tracking],
            None,
        )?;
        return Ok(Some(String::from_utf8_lossy(&oid).trim().to_string()));
    }
    // The fetch failed: a missing ref (fine, empty board) or a real failure.
    // `ls-remote --exit-code` exits 2 when the remote is reachable but
    // has no matching ref.
    let probe = git_network(
        &opts.repo,
        &["ls-remote", "--exit-code", &opts.remote, CLAIMS_REF],
        budget,
    )?;
    if probe.status.code() == Some(2) {
        return Ok(None);
    }
    Err(SyncError::Git {
        args: format!("fetch {} {refspec}", opts.remote),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

fn read_board(repo: &Path, commit: &str) -> Result<Vec<Claim>, SyncError> {
    let spec = format!("{commit}:{BLOB_NAME}");
    let out = git(repo, &["cat-file", "blob", &spec], None)?;
    if !out.status.success() {
        // A commit without the blob (e.g. written by a future version under
        // another name) is treated as corrupt rather than as empty, so we
        // never overwrite claims we can't read.
        return Err(SyncError::Git {
            args: format!("cat-file blob {spec}"),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    if out.stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let board: SharedBoard =
        serde_json::from_slice(&out.stdout).map_err(SyncError::CorruptRemote)?;
    Ok(board.claims)
}

/// Write blob, tree and a parentless commit holding `claims`; return the commit id.
fn write_commit(repo: &Path, claims: &[Claim]) -> Result<String, SyncError> {
    let json = to_json(claims);
    let blob = git_ok(repo, &["hash-object", "-w", "--stdin"], Some(&json))?;
    let blob = String::from_utf8_lossy(&blob).trim().to_string();
    let entry = format!("100644 blob {blob}\t{BLOB_NAME}\n");
    let tree = git_ok(repo, &["mktree"], Some(entry.as_bytes()))?;
    let tree = String::from_utf8_lossy(&tree).trim().to_string();
    let msg = format!("yonk claims: {} live claim(s)\n", claims.len());
    let commit = git_ok(
        repo,
        &["commit-tree", "--no-gpg-sign", &tree],
        Some(msg.as_bytes()),
    )?;
    Ok(String::from_utf8_lossy(&commit).trim().to_string())
}

/// Push `commit` to the claims ref only if the remote still holds `expected`
/// (`None`: the ref must not exist). Ok(false) when the lease was lost.
fn push(
    opts: &SyncOptions,
    commit: &str,
    expected: Option<&str>,
    budget: &mut Budget,
) -> Result<bool, SyncError> {
    let lease = format!("--force-with-lease={CLAIMS_REF}:{}", expected.unwrap_or(""));
    let refspec = format!("{commit}:{CLAIMS_REF}");
    let out = git_network(
        &opts.repo,
        &[
            "push",
            "--quiet",
            "--no-verify",
            "--porcelain",
            &lease,
            &opts.remote,
            &refspec,
        ],
        budget,
    )?;
    if out.status.success() {
        return Ok(true);
    }
    // Porcelain marks rejected refs with `!`; anything else (unreachable
    // remote, permissions) is a hard error, not a retry.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let rejected = stdout
        .lines()
        .any(|l| l.starts_with('!') && l.contains(CLAIMS_REF));
    if rejected {
        return Ok(false);
    }
    Err(SyncError::Git {
        args: format!("push {} {refspec}", opts.remote),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

fn to_json(claims: &[Claim]) -> Vec<u8> {
    let board = SharedBoard {
        version: 1,
        claims: claims.to_vec(),
    };
    let mut json = serde_json::to_vec_pretty(&board).unwrap_or_else(|_| b"{}".to_vec());
    json.push(b'\n');
    json
}

fn git_command(repo: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        // commit-tree needs an identity; claims commits are machine-made.
        .env("GIT_AUTHOR_NAME", "yonk")
        .env("GIT_AUTHOR_EMAIL", "yonk@localhost")
        .env("GIT_COMMITTER_NAME", "yonk")
        .env("GIT_COMMITTER_EMAIL", "yonk@localhost")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Run a local git command. Anything that talks to the remote goes through
/// [`git_network`] instead.
fn git(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Output, SyncError> {
    let mut cmd = git_command(repo, args);
    cmd.stdin(if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = cmd.spawn().map_err(SyncError::Spawn)?;
    if let (Some(input), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // Inputs are small (one claims file); drop closes the pipe.
        pipe.write_all(input).map_err(SyncError::Spawn)?;
    }
    child.wait_with_output().map_err(SyncError::Spawn)
}

/// The network time one sync may still use.
struct Budget {
    limit: Duration,
    left: Duration,
}

impl Budget {
    fn new(limit: Duration) -> Self {
        Budget { limit, left: limit }
    }
}

/// Run a git command that talks to the remote, for at most the time left in
/// `budget`. When that runs out, git and the transport it started (ssh,
/// upload-pack) are killed and the result is [`SyncError::Timeout`].
fn git_network(repo: &Path, args: &[&str], budget: &mut Budget) -> Result<Output, SyncError> {
    let timeout = || SyncError::Timeout {
        args: args.join(" "),
        after: budget.limit,
    };
    if budget.left.is_zero() {
        return Err(timeout());
    }
    let mut cmd = git_command(repo, args);
    cmd.stdin(Stdio::null());
    // A group of its own, so that the transport can be killed with git.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let start = Instant::now();
    let mut child = cmd.spawn().map_err(SyncError::Spawn)?;
    let pipes = drain(child.stdout.take()).and_then(|o| Ok((o, drain(child.stderr.take())?)));
    let (stdout, stderr) = match pipes {
        Ok(pipes) => pipes,
        Err(e) => {
            kill_tree(&mut child);
            return Err(SyncError::Spawn(e));
        }
    };
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                kill_tree(&mut child);
                return Err(SyncError::Spawn(e));
            }
        }
        let left = budget.left.saturating_sub(start.elapsed());
        if left.is_zero() {
            kill_tree(&mut child);
            return Err(timeout());
        }
        std::thread::sleep(pause.min(left));
        pause = (pause * 2).min(Duration::from_millis(10));
    };
    // Not a join: a process that outlives git (an ssh ControlPersist master)
    // can hold a pipe open for as long as it likes.
    let exited = Instant::now();
    let out = Output {
        status,
        stdout: collect(&stdout, exited),
        stderr: collect(&stderr, exited),
    };
    budget.left = budget.left.saturating_sub(start.elapsed());
    Ok(out)
}

/// Read `pipe` to its end on a thread, so that the child never blocks on a
/// full pipe, and send on the first [`MAX_CAPTURE`] bytes.
fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> std::io::Result<Receiver<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    if let Some(mut pipe) = pipe {
        std::thread::Builder::new().spawn(move || {
            let mut buf = [0u8; 8192];
            let mut room = MAX_CAPTURE;
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let keep = n.min(room);
                        if keep > 0 {
                            room -= keep;
                            // The receiver may have stopped listening.
                            let _ = tx.send(buf[..keep].to_vec());
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
        })?;
    }
    Ok(rx)
}

/// What [`drain`] read, waiting for the pipe to close until [`PIPE_GRACE`]
/// after `exited`.
fn collect(chunks: &Receiver<Vec<u8>>, exited: Instant) -> Vec<u8> {
    let mut all = Vec::new();
    while let Ok(chunk) = chunks.recv_timeout(PIPE_GRACE.saturating_sub(exited.elapsed())) {
        all.extend_from_slice(&chunk);
    }
    all
}

/// Kill `child` and, on Unix, its process group, then reap it. The group gets
/// a TERM first: git then removes its lock files, and a ref lock left behind
/// would fail every later sync.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        // Through `sh`, as std can't signal a group. The child is not reaped
        // until the end, so its pid can't be reused as another group's id.
        let signal = |name: &str| {
            let _ = Command::new("sh")
                .args(["-c", "kill -s \"$1\" -- \"-$2\"", "sh", name])
                .arg(child.id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        };
        signal("TERM");
        std::thread::sleep(TERM_GRACE);
        signal("KILL");
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn git_ok(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, SyncError> {
    let out = git(repo, args, stdin)?;
    if !out.status.success() {
        return Err(SyncError::Git {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

/// `<board dir>/claims.<name>.json`.
fn state_path(board: &Board, name: &str) -> PathBuf {
    let dir = board.path().parent().unwrap_or(Path::new("."));
    dir.join(format!("claims.{name}.json"))
}

fn read_state(path: &Path) -> Option<Vec<Claim>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice::<SharedBoard>(&bytes)
            .ok()
            .map(|b| b.claims),
        Err(e) if e.kind() == ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

fn write_state(path: &Path, claims: &[Claim]) -> Result<(), SyncError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let err = |source| SyncError::State {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = path.with_extension(format!(
        "json.tmp.{}.{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let res = fs::write(&tmp, to_json(claims)).and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res.map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Target {
        Target::parse(s).unwrap()
    }

    fn c(agent: &str, path: &str, created_at: u64, ttl_secs: u64) -> Claim {
        let target = t(path);
        Claim {
            agent: agent.into(),
            branch: "main".into(),
            path: target.path,
            symbol: target.symbol,
            intent: Intent::Replace,
            created_at,
            ttl_secs,
        }
    }

    fn run(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    /// A bare remote and two clones of it, each with its own local board.
    struct World {
        root: PathBuf,
    }

    struct Clone {
        board: Board,
        opts: SyncOptions,
    }

    impl World {
        fn new(name: &str) -> Self {
            static N: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().join(format!(
                "yonk-claims-sync-{name}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            run(&root, &["init", "--quiet", "--bare", "remote.git"]);
            World { root }
        }

        fn clone(&self, name: &str) -> Clone {
            let dir = self.root.join(name);
            fs::create_dir_all(&dir).unwrap();
            run(&dir, &["init", "--quiet"]);
            let url = self.root.join("remote.git");
            run(&dir, &["remote", "add", "origin", url.to_str().unwrap()]);
            Clone {
                board: Board::for_git_dir(&dir.join(".git")),
                opts: SyncOptions::new(dir, "origin"),
            }
        }

        /// The claims stored on the remote ref, read straight from the bare repo.
        fn remote_claims(&self) -> Vec<Claim> {
            read_board(&self.root.join("remote.git"), CLAIMS_REF).unwrap()
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    impl Clone {
        fn claim(&self, agent: &str, target: &str, ttl: u64, now: u64) {
            let r = self
                .board
                .claim(agent, "main", &[t(target)], ttl, false, now)
                .unwrap();
            assert!(r.written);
        }

        fn sync(&self, now: u64) -> SyncReport {
            sync(&self.board, &self.opts, now).unwrap()
        }

        fn who(&self, now: u64) -> Vec<String> {
            let v = who_synced(&self.board, &self.opts, None, now).unwrap();
            assert_eq!(v.warning, None);
            v.claims
                .iter()
                .map(|c| format!("{} {}", c.agent, c.target()))
                .collect()
        }
    }

    #[test]
    fn merge_by_entity_and_ttl() {
        // (claim sets, now, expected (agent, target, created_at))
        type Case = (Vec<Vec<Claim>>, u64, Vec<(&'static str, &'static str, u64)>);
        let cases: Vec<Case> = vec![
            // Union of distinct claims, sorted by path.
            (
                vec![
                    vec![c("a", "b.rs", 0, 100)],
                    vec![c("b", "a.rs::f", 0, 100)],
                ],
                10,
                vec![("b", "a.rs::f", 0), ("a", "b.rs", 0)],
            ),
            // Same agent and entity: the later-expiring copy wins.
            (
                vec![
                    vec![c("a", "x.rs::f", 0, 100)],
                    vec![c("a", "x.rs::f", 50, 100)],
                ],
                60,
                vec![("a", "x.rs::f", 50)],
            ),
            (
                vec![
                    vec![c("a", "x.rs::f", 50, 10)],
                    vec![c("a", "x.rs::f", 0, 100)],
                ],
                55,
                vec![("a", "x.rs::f", 0)],
            ),
            // Same entity, different agents (a forced claim): both kept.
            (
                vec![vec![c("a", "x.rs", 0, 100), c("b", "x.rs", 0, 100)]],
                1,
                vec![("a", "x.rs", 0), ("b", "x.rs", 0)],
            ),
            // Expired claims drop out.
            (
                vec![vec![c("a", "x.rs", 0, 10)], vec![c("b", "y.rs", 0, 100)]],
                10,
                vec![("b", "y.rs", 0)],
            ),
            // Duplicates collapse.
            (
                vec![vec![c("a", "x.rs", 5, 10)], vec![c("a", "x.rs", 5, 10)]],
                6,
                vec![("a", "x.rs", 5)],
            ),
        ];
        for (i, (sets, now, want)) in cases.into_iter().enumerate() {
            let got = merge_claims(sets.iter().map(Vec::as_slice), now);
            let got: Vec<_> = got
                .iter()
                .map(|c| (c.agent.clone(), c.target().to_string(), c.created_at))
                .collect();
            let want: Vec<_> = want
                .into_iter()
                .map(|(a, t, n)| (a.to_string(), t.to_string(), n))
                .collect();
            assert_eq!(got, want, "case {i}");
        }
    }

    #[test]
    fn exact_ties_do_not_depend_on_order() {
        let base = || c("a", "x.rs::f", 5, 10);
        let intent = |intent| Claim { intent, ..base() };
        let on = |branch: &str, intent| Claim {
            branch: branch.into(),
            intent,
            ..base()
        };
        // (what decides, winner, loser)
        let cases = [
            (
                "replace over remove",
                intent(Intent::Replace),
                intent(Intent::Remove),
            ),
            (
                "remove over extend",
                intent(Intent::Remove),
                intent(Intent::Extend),
            ),
            (
                "extend over read",
                intent(Intent::Extend),
                intent(Intent::Read),
            ),
            (
                "greatest branch",
                on("b", Intent::Extend),
                on("a", Intent::Extend),
            ),
            (
                "intent before branch",
                on("a", Intent::Replace),
                on("b", Intent::Read),
            ),
            // Both expire at u64::MAX, where `expires_at` saturates.
            (
                "longest TTL",
                c("a", "x.rs::f", 5, u64::MAX),
                c("a", "x.rs::f", 5, u64::MAX - 1),
            ),
        ];
        for (what, win, lose) in cases {
            assert_eq!(win.expires_at(), lose.expires_at(), "{what}: not a tie");
            let want = vec![win.clone()];
            for pair in [[win.clone(), lose.clone()], [lose, win]] {
                let [first, second] = &pair;
                let apart = [std::slice::from_ref(first), std::slice::from_ref(second)];
                assert_eq!(merge_claims(apart, 6), want, "{what}: two sets");
                assert_eq!(merge_claims([&pair[..]], 6), want, "{what}: one set");
            }
        }
    }

    #[test]
    fn claims_made_in_one_clone_are_visible_in_the_other() {
        let w = World::new("visible");
        let (a, b) = (w.clone("a"), w.clone("b"));

        // Nothing anywhere yet: syncing an empty board pushes nothing.
        let r = b.sync(1000);
        assert!(!r.pushed && r.claims.is_empty());

        a.claim("alice", "src/a.ts::foo", 3600, 1000);
        let r = a.sync(1000);
        assert!(r.pushed);
        assert_eq!(r.attempts, 1);

        b.claim("bob", "src/b.go", 3600, 1001);
        assert_eq!(b.who(1001), ["alice src/a.ts::foo", "bob src/b.go"]);
        assert_eq!(a.who(1002), ["alice src/a.ts::foo", "bob src/b.go"]);
        assert_eq!(w.remote_claims().len(), 2);

        // Another sync with nothing new doesn't push.
        assert!(!a.sync(1003).pushed);

        // A remote claim shows up as a conflict before claiming with --sync.
        let view = who_synced(&a.board, &a.opts, None, 1004).unwrap();
        let hits = conflicts(&view.claims, "alice", &[t("src/b.go::Run")]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].agent, "bob");
        assert!(conflicts(&view.claims, "bob", &[t("src/b.go")]).is_empty());

        // The filter applies to the merged view.
        let only_b = who_synced(&a.board, &a.opts, Some(&t("src/b.go")), 1004).unwrap();
        assert_eq!(only_b.claims.len(), 1);
    }

    #[test]
    fn synced_conflicts_respect_intent() {
        let with = |intent| Claim {
            intent,
            ..c("bob", "src/b.go::Run", 0, 100)
        };
        for held in Intent::ALL {
            for wanted in Intent::ALL {
                let claims = [with(held)];
                let hits = conflicts_with_intent(&claims, "alice", &[t("src/b.go")], wanted);
                assert_eq!(
                    hits.len(),
                    usize::from(held.clashes_with(wanted)),
                    "{held} vs {wanted}"
                );
                assert!(conflicts_with_intent(&claims, "bob", &[t("src/b.go")], wanted).is_empty());
            }
        }
        // The old entry point keeps treating the request as a replace.
        assert_eq!(
            conflicts(&[with(Intent::Extend)], "alice", &[t("src/b.go")]).len(),
            1
        );
        assert!(conflicts(&[with(Intent::Read)], "alice", &[t("src/b.go")]).is_empty());
    }

    #[test]
    fn intent_survives_the_shared_board_and_old_boards_load() {
        let mut claim = c("bob", "src/b.go", 0, 100);
        claim.intent = Intent::Extend;
        let raw = to_json(std::slice::from_ref(&claim));
        let back: SharedBoard = serde_json::from_slice(&raw).unwrap();
        assert_eq!(back.claims, [claim]);
        let old: SharedBoard = serde_json::from_str(
            r#"{"version":1,"claims":[{"agent":"a","branch":"m","path":"x","created_at":0,"ttl_secs":9}]}"#,
        )
        .unwrap();
        assert_eq!(old.claims[0].intent, Intent::Replace);
    }

    #[test]
    fn expired_claims_drop_out() {
        let w = World::new("expiry");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "short.py", 10, 1000);
        a.claim("alice", "long.py", 1000, 1000);
        a.sync(1000);
        assert_eq!(b.who(1005), ["alice long.py", "alice short.py"]);

        // Past its TTL the short claim is gone from views...
        assert_eq!(b.who(1010), ["alice long.py"]);
        // ...and B's sync pruned it from the shared ref too.
        let remote = w.remote_claims();
        assert_eq!(remote.len(), 1);
        assert_eq!(remote[0].path, "long.py");

        // The cached view also respects expiry.
        assert_eq!(cached_remote(&b.board, 1005).len(), 1);
        assert!(cached_remote(&b.board, 2000).is_empty());
    }

    #[test]
    fn released_claims_leave_the_ref() {
        let w = World::new("release");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "x.ts::f", 3600, 1000);
        a.claim("alice", "y.ts", 3600, 1000);
        a.sync(1000);
        b.claim("bob", "z.ts", 3600, 1000);
        b.sync(1000);

        assert_eq!(a.board.release("alice", &[t("x.ts")], 1001).unwrap(), 1);
        a.sync(1001);
        assert_eq!(b.who(1002), ["alice y.ts", "bob z.ts"]);

        // Re-claiming refreshes rather than duplicates.
        a.claim("alice", "y.ts", 3600, 1500);
        a.sync(1500);
        let remote = w.remote_claims();
        assert_eq!(remote.len(), 2);
        assert!(remote
            .iter()
            .any(|c| c.path == "y.ts" && c.created_at == 1500));
    }

    #[test]
    fn a_conflicting_push_retries() {
        let w = World::new("race");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "a.rs", 3600, 1000);
        b.claim("bob", "b.rs", 3600, 1000);

        // Between A's fetch and A's push, B pushes: A's lease is lost, so A
        // must fetch again, merge B's claim and push on the second round.
        let mut hook = |attempt: u32| {
            if attempt == 1 {
                assert!(b.sync(1000).pushed);
            }
        };
        let r = sync_with_hook(&a.board, &a.opts, 1000, &mut hook).unwrap();
        assert_eq!(r.attempts, 2);
        assert!(r.pushed);
        assert_eq!(r.claims.len(), 2);
        assert_eq!(w.remote_claims().len(), 2);
        assert_eq!(b.who(1001), ["alice a.rs", "bob b.rs"]);
    }

    #[test]
    fn a_push_lost_every_time_gives_up_with_an_error() {
        let w = World::new("contended");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "a.rs", 3600, 1000);
        let mut n = 0;
        let mut hook = |_| {
            n += 1;
            b.claim("bob", &format!("b{n}.rs"), 3600, 1000);
            assert!(b.sync(1000).pushed);
        };
        let opts = SyncOptions {
            max_attempts: 3,
            ..a.opts.clone()
        };
        let err = sync_with_hook(&a.board, &opts, 1000, &mut hook).unwrap_err();
        assert!(matches!(err, SyncError::PushRejected(3)), "{err}");
    }

    #[test]
    fn offline_falls_back_to_local_and_cached_claims() {
        let w = World::new("offline");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "a.rs", 3600, 1000);
        a.sync(1000);
        b.claim("bob", "b.rs", 3600, 1000);
        b.sync(1000);

        // The remote disappears (offline, deleted, wrong URL).
        fs::remove_dir_all(w.root.join("remote.git")).unwrap();
        b.claim("bob", "c.rs", 3600, 1001);
        assert!(sync(&b.board, &b.opts, 1001).is_err());
        let v = sync_or_local(&b.board, &b.opts, 1001).unwrap();
        let warning = v.warning.expect("a warning");
        assert!(warning.contains("origin"), "{warning}");
        assert!(v.report.is_none());
        let names: Vec<_> = v.claims.iter().map(|c| c.target().to_string()).collect();
        assert_eq!(names, ["a.rs", "b.rs", "c.rs"]);

        // A remote that never existed: local claims only, still no error.
        let lonely = Clone {
            board: b.board.clone(),
            opts: SyncOptions::new(b.opts.repo.clone(), "no-such-remote"),
        };
        let v = who_synced(&lonely.board, &lonely.opts, None, 1001).unwrap();
        assert!(v.warning.is_some());
        assert!(v.claims.iter().any(|c| c.path == "c.rs"));
    }

    #[test]
    fn corrupt_remote_board_is_not_overwritten() {
        let w = World::new("corrupt");
        let a = w.clone("a");
        // Publish garbage on the ref by hand.
        let blob = git_ok(
            &a.opts.repo,
            &["hash-object", "-w", "--stdin"],
            Some(b"{nope"),
        )
        .unwrap();
        let entry = format!(
            "100644 blob {}\t{BLOB_NAME}\n",
            String::from_utf8_lossy(&blob).trim()
        );
        let tree = git_ok(&a.opts.repo, &["mktree"], Some(entry.as_bytes())).unwrap();
        let tree = String::from_utf8_lossy(&tree).trim().to_string();
        let commit = git_ok(
            &a.opts.repo,
            &["commit-tree", "--no-gpg-sign", &tree],
            Some(b"x\n"),
        )
        .unwrap();
        let commit = String::from_utf8_lossy(&commit).trim().to_string();
        run(
            &a.opts.repo,
            &[
                "push",
                "--quiet",
                "origin",
                &format!("{commit}:{CLAIMS_REF}"),
            ],
        );

        a.claim("alice", "a.rs", 3600, 1000);
        assert!(matches!(
            sync(&a.board, &a.opts, 1000),
            Err(SyncError::CorruptRemote(_))
        ));
        let v = who_synced(&a.board, &a.opts, None, 1000).unwrap();
        assert!(v.warning.is_some());
        assert_eq!(v.claims.len(), 1);
        // The ref still holds the unreadable board, untouched.
        let out = git(&w.root.join("remote.git"), &["rev-parse", CLAIMS_REF], None).unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), commit);
    }

    #[cfg(unix)]
    impl World {
        /// Make `clone`'s remote command `key` (`uploadpack` for a fetch,
        /// `receivepack` for a push) record its pid and then hang.
        fn hang(&self, clone: &Clone, key: &str) {
            let pid = self.root.join("pid");
            let hang = format!("echo $$ > '{}'; exec sleep 60 #", pid.display());
            let key = format!("remote.origin.{key}");
            run(&clone.opts.repo, &["config", &key, &hang]);
        }

        /// Assert that the hung remote command ran and is gone.
        fn assert_hung_command_is_gone(&self) {
            let pid = fs::read_to_string(self.root.join("pid")).expect("the command ran");
            let start = Instant::now();
            loop {
                let out = Command::new("ps")
                    .args(["-o", "stat=", "-p", pid.trim()])
                    .output()
                    .unwrap();
                let stat = String::from_utf8_lossy(&out.stdout).trim().to_string();
                // An orphan stays a zombie where init doesn't reap.
                if stat.is_empty() || stat.starts_with('Z') {
                    return;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(2),
                    "{pid} is still running: {stat}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_hanging_fetch_falls_back_to_local_claims() {
        let w = World::new("hang-fetch");
        let (a, mut b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "a.rs", 3600, 1000);
        a.sync(1000);
        b.sync(1000);
        b.claim("bob", "b.rs", 3600, 1001);
        w.hang(&b, "uploadpack");
        b.opts.network_timeout = Duration::from_secs(1);

        let start = Instant::now();
        let v = sync_or_local(&b.board, &b.opts, 1001).unwrap();
        let took = start.elapsed();
        assert!(
            took < b.opts.network_timeout + Duration::from_secs(2),
            "{took:?}"
        );
        w.assert_hung_command_is_gone();
        let warning = v.warning.expect("a warning");
        assert!(warning.contains("timed out"), "{warning}");
        assert!(v.report.is_none());
        let names: Vec<_> = v.claims.iter().map(|c| c.target().to_string()).collect();
        assert_eq!(names, ["a.rs", "b.rs"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_hanging_push_is_not_recorded_as_pushed() {
        let w = World::new("hang-push");
        let mut a = w.clone("a");
        a.claim("alice", "a.rs", 3600, 1000);
        a.sync(1000);
        let paths = ["pushed", "remote"].map(|n| state_path(&a.board, n));
        let state = || paths.each_ref().map(|p| fs::read(p).unwrap());
        let before = state();
        a.claim("alice", "b.rs", 3600, 1001);
        w.hang(&a, "receivepack");
        a.opts.network_timeout = Duration::from_secs(1);

        let err = sync(&a.board, &a.opts, 1001).unwrap_err();
        assert!(matches!(err, SyncError::Timeout { .. }), "{err}");
        assert!(err.to_string().contains("git push"), "{err}");
        w.assert_hung_command_is_gone();
        assert_eq!(state(), before);
        assert_eq!(w.remote_claims().len(), 1);

        // The remote answers again: the next sync pushes the claim.
        run(
            &a.opts.repo,
            &["config", "--unset", "remote.origin.receivepack"],
        );
        a.opts.network_timeout = DEFAULT_NETWORK_TIMEOUT;
        assert!(a.sync(1002).pushed);
        assert_eq!(w.remote_claims().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_chatty_remote_does_not_block() {
        let w = World::new("chatty");
        let (a, b) = (w.clone("a"), w.clone("b"));
        a.claim("alice", "a.rs", 3600, 1000);
        a.sync(1000);
        // Far more than a pipe holds.
        let chatty = "head -c 1000000 /dev/zero >&2; git-upload-pack";
        run(
            &b.opts.repo,
            &["config", "remote.origin.uploadpack", chatty],
        );
        assert_eq!(b.who(1001), ["alice a.rs"]);
    }

    #[test]
    fn timeout_limits_do_not_panic() {
        let w = World::new("limits");
        let mut a = w.clone("a");
        a.claim("alice", "a.rs", 3600, 1000);
        a.opts.network_timeout = Duration::ZERO;
        let err = sync(&a.board, &a.opts, 1000).unwrap_err();
        assert!(matches!(err, SyncError::Timeout { .. }), "{err}");
        a.opts.network_timeout = Duration::MAX;
        assert!(a.sync(1000).pushed);
    }

    #[test]
    fn tracking_ref_names_are_safe() {
        assert_eq!(tracking_ref("origin"), "refs/yonk/remotes/origin/claims");
        assert_eq!(
            tracking_ref("/tmp/x y.git"),
            "refs/yonk/remotes/_tmp_x_y_git/claims"
        );
    }
}
