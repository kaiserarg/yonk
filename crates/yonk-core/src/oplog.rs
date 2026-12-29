//! The op log behind `yonk undo` (bead yonk-5ns.8).
//!
//! Before a Yonk command changes refs, the index or files (`sync`, `land`,
//! `save`, `resolve`, `setup`), [`record`] snapshots the repository state
//! into one commit under `refs/yonk/oplog/<worktree>/<seq>`:
//!
//! ```text
//! <op commit>        subject "yonk op: <command>", parent HEAD (keeps it alive)
//! └── tree
//!     ├── refs       "branch refs/heads/x\nhead <oid>\nrebase 0\n"
//!     ├── index      the raw `.git/index` bytes (unmerged stages included)
//!     ├── worktree/  every tracked and untracked, non-ignored file, as is
//!     ├── state/     MERGE_HEAD, MERGE_MSG, ORIG_HEAD, ... when present
//!     ├── conflicts/ the conflict packets under `.git/yonk/conflicts`, when any
//!     └── merge-run  the merge's cross-file record, `.git/yonk/merge-run`, when present
//! ```
//!
//! [`undo`] restores one of those snapshots: the branch ref and HEAD, the
//! worktree files, the index (byte for byte, so a conflicted merge comes
//! back conflicted), the merge state files and the conflict packets (bead
//! yonk-iuhv: a packet the restored state lacks is cleared, so `yonk
//! conflicts` never lists a stale one, and one it had comes back) and the
//! merge's cross-file record `.git/yonk/merge-run` (bead yonk-id8d: cleared
//! when the restored state had none, so `yonk conflicts` and `yonk check`
//! never read the links of an undone merge). It
//! first records the current state as an `undo` op, so an undo is itself one `yonk undo` away, and
//! nothing it overwrites is lost. [`plan`] says what an undo would change
//! without changing anything.
//!
//! Each worktree has its own log (linked worktrees share the ref store), and
//! only the last [`KEEP`] ops are kept. Ignored files, git config, stashes,
//! remote-tracking refs and anything already pushed are not undone.

use std::collections::{BTreeMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How many ops each worktree's log keeps.
pub const KEEP: usize = 50;

/// The ref namespace of the op log.
pub const REF_PREFIX: &str = "refs/yonk/oplog/";

/// Per-worktree git state files that a snapshot carries (when present).
pub const STATE_FILES: &[&str] = &[
    "MERGE_HEAD",
    "MERGE_MSG",
    "MERGE_MODE",
    "AUTO_MERGE",
    "ORIG_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "SQUASH_MSG",
];

/// The merge driver's cross-file record of the merge in progress, relative
/// to the git dir (bead yonk-slg.60). A snapshot carries it as the
/// top-level blob `merge-run`; the plan names it with the state files.
pub const MERGE_RUN: &str = "yonk/merge-run";

/// Errors from the op log.
#[derive(Debug, thiserror::Error)]
pub enum OplogError {
    /// A git command failed.
    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },
    /// Reading or writing a file failed.
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// Not inside a git worktree (or a bare repository).
    #[error("not inside a git worktree")]
    NotARepo,
    /// The log has fewer ops than asked for.
    #[error("the op log has {have} op(s); cannot undo {want}")]
    TooFew { have: usize, want: usize },
    /// A snapshot that can't be restored, or a corrupt one.
    #[error("{0}")]
    Unrestorable(String),
}

type Result<T> = std::result::Result<T, OplogError>;

/// One recorded op: the state just before `command` ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Op {
    /// Sequence number within the worktree's log (increasing).
    pub seq: u64,
    /// The full ref name.
    pub refname: String,
    /// The op commit.
    pub commit: String,
    /// The command it was recorded before (`save`, `sync`, ..., `undo`).
    pub command: String,
    /// When it was recorded (Unix seconds).
    pub time: u64,
}

/// The HEAD side of a snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeadState {
    /// `refs/heads/<name>` when on a branch, `None` when detached.
    pub branch: Option<String>,
    /// The commit HEAD points at; `None` on an unborn branch.
    pub head: Option<String>,
    /// A rebase was in progress.
    pub rebase: bool,
}

/// What an undo changes, computed before anything is changed.
#[derive(Clone, Debug)]
pub struct Plan {
    /// The op whose recorded state is restored.
    pub target: Op,
    /// The ops undone (newest first); `target` is the last.
    pub undone: Vec<Op>,
    /// HEAD now.
    pub from: HeadState,
    /// HEAD after the undo.
    pub to: HeadState,
    /// Worktree files that change: (`A`|`M`|`D`|`T`, path), relative to the
    /// worktree root. `A` is created by the undo, `D` deleted.
    pub files: Vec<(char, String)>,
    /// Nested repositories and worktrees (gitlinks) that differ but are left
    /// in place: undo never deletes or replaces one.
    pub kept: Vec<String>,
    /// Whether the index changes.
    pub index_changes: bool,
    /// State files removed by the undo (e.g. `MERGE_HEAD` of a conflicted
    /// merge), [`MERGE_RUN`] among them.
    pub state_removed: Vec<String>,
    /// State files written by the undo.
    pub state_restored: Vec<String>,
    /// A rebase in progress now that the undo abandons.
    pub quits_rebase: bool,
    /// Conflict packets that change, relative to `.git/yonk/conflicts`
    /// (`a/b.py.json`): `A` restored, `M` restored to its old content, `D`
    /// cleared. An op recorded before packets were snapshotted has none, so
    /// its undo clears every packet.
    pub packets: Vec<(char, String)>,
}

impl Plan {
    /// True when the undo would change nothing at all.
    pub fn is_noop(&self) -> bool {
        self.from == self.to
            && self.files.is_empty()
            && !self.index_changes
            && self.state_removed.is_empty()
            && self.state_restored.is_empty()
            && !self.quits_rebase
            && self.packets.is_empty()
    }
}

/// The repository a worktree belongs to, as the op log needs it.
struct Repo {
    top: PathBuf,
    git_dir: PathBuf,
    /// The log's ref prefix for this worktree: `refs/yonk/oplog/<key>/`.
    prefix: String,
}

impl Repo {
    fn open(dir: &Path) -> Result<Repo> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-dir",
                "--git-common-dir",
            ])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| OplogError::NotARepo)?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let (Some(top), Some(git_dir), Some(common)) = (lines.next(), lines.next(), lines.next())
        else {
            return Err(OplogError::NotARepo);
        };
        if !out.status.success() || top.is_empty() {
            return Err(OplogError::NotARepo);
        }
        let git_dir = PathBuf::from(git_dir);
        let key = if Path::new(common) == git_dir {
            "main".to_owned()
        } else {
            let name = git_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Git reuses a removed worktree's admin name, so the key also
            // hashes the worktree's path: a new worktree never inherits an
            // old one's log.
            format!("wt-{}-{:016x}", ref_safe(&name), fnv1a(top.as_bytes()))
        };
        Ok(Repo {
            top: PathBuf::from(top),
            git_dir,
            prefix: format!("{REF_PREFIX}{key}/"),
        })
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        let out = self.git_raw(args, None, &[])?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Runs `git -C <top> <args>` with optional stdin and extra env vars;
    /// returns stdout, or an error with stderr.
    fn git_raw(
        &self,
        args: &[&str],
        stdin: Option<&[u8]>,
        env: &[(&str, &Path)],
    ) -> Result<Vec<u8>> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.top).args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }
        cmd.stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let failed = |stderr: String| OplogError::Git {
            args: args.join(" "),
            stderr,
        };
        let mut child = cmd.spawn().map_err(|e| failed(e.to_string()))?;
        if let Some(input) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(input).map_err(|e| failed(e.to_string()))?;
            }
        }
        let out = child
            .wait_with_output()
            .map_err(|e| failed(e.to_string()))?;
        if !out.status.success() {
            return Err(failed(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ));
        }
        Ok(out.stdout)
    }

    /// The absolute path of a per-worktree git file (`index`, `MERGE_HEAD`).
    fn git_path(&self, name: &str) -> PathBuf {
        self.git_dir.join(name)
    }

    fn hash_blob(&self, bytes: &[u8]) -> Result<String> {
        let out = self.git_raw(&["hash-object", "-w", "--stdin"], Some(bytes), &[])?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    fn mktree(&self, entries: &[(&str, &str, &str, String)]) -> Result<String> {
        let mut input = String::new();
        for (mode, kind, oid, name) in entries {
            input.push_str(&format!("{mode} {kind} {oid}\t{name}\n"));
        }
        let out = self.git_raw(&["mktree"], Some(input.as_bytes()), &[])?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    fn head_state(&self) -> Result<HeadState> {
        let branch = self
            .git(&["symbolic-ref", "-q", "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let head = self
            .git(&["rev-parse", "--verify", "-q", "HEAD^{commit}"])
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let rebase =
            self.git_path("rebase-merge").exists() || self.git_path("rebase-apply").exists();
        Ok(HeadState {
            branch,
            head,
            rebase,
        })
    }

    /// A tree of the worktree as it is: tracked and untracked files that
    /// aren't ignored. Uses a throwaway copy of the index, so the stat cache
    /// makes it cheap and the real index is untouched.
    fn snapshot_worktree(&self) -> Result<String> {
        let tmp = self
            .git_dir
            .join(format!("yonk-oplog-index.{}", std::process::id()));
        let result = (|| {
            let index = self.git_path("index");
            if index.exists() {
                copy_index(&index, &tmp)?;
            }
            let env = [("GIT_INDEX_FILE", tmp.as_path())];
            self.git_raw(&["add", "-A", "--", ":/"], None, &env)?;
            let out = self.git_raw(&["write-tree"], None, &env)?;
            Ok(String::from_utf8_lossy(&out).trim().to_owned())
        })();
        let _ = std::fs::remove_file(&tmp);
        result
    }

    /// A tree that reaches every blob the index names, or `None` when it
    /// can't be built (best effort: the snapshot still works without it).
    fn index_objects(&self) -> Option<String> {
        let index = self.git_path("index");
        if !index.exists() {
            return None;
        }
        let tmp = self
            .git_dir
            .join(format!("yonk-oplog-objects.{}", std::process::id()));
        let fast = std::fs::copy(&index, &tmp).ok().and_then(|_| {
            let env = [("GIT_INDEX_FILE", tmp.as_path())];
            self.git_raw(&["write-tree"], None, &env).ok()
        });
        let _ = std::fs::remove_file(&tmp);
        if let Some(out) = fast {
            return Some(String::from_utf8_lossy(&out).trim().to_owned());
        }
        // Unmerged entries: one flat tree of the distinct blobs, by id.
        let out = self.git_raw(&["ls-files", "-s", "-z"], None, &[]).ok()?;
        let mut blobs: Vec<String> = out
            .split(|b| *b == 0)
            .filter_map(|e| {
                let e = String::from_utf8_lossy(e);
                let mut f = e.split(' ');
                let (mode, oid) = (f.next()?, f.next()?);
                (mode != "160000" && !oid.is_empty()).then(|| oid.to_owned())
            })
            .collect();
        blobs.sort();
        blobs.dedup();
        let entries: Vec<(&str, &str, &str, String)> = blobs
            .iter()
            .map(|o| ("100644", "blob", o.as_str(), o.clone()))
            .collect();
        self.mktree(&entries).ok()
    }

    /// What an index says, without its cached stats: each entry's flags,
    /// mode, id, stage and path.
    fn list_index(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let tmp = self
            .git_dir
            .join(format!("yonk-oplog-list.{}", std::process::id()));
        let result = std::fs::write(&tmp, bytes)
            .map_err(io(&tmp))
            .and_then(|()| {
                let env = [("GIT_INDEX_FILE", tmp.as_path())];
                self.git_raw(&["ls-files", "-s", "-v", "-z"], None, &env)
            });
        let _ = std::fs::remove_file(&tmp);
        result
    }

    /// A tree of the conflict packets under `<git_dir>/yonk/conflicts`, or
    /// `None` when there are none. A packet whose path isn't plain UTF-8, or
    /// holds a tab, newline or quote, is left out.
    fn packet_tree(&self) -> Result<Option<String>> {
        let root = self.git_dir.join(crate::packet::DIR);
        let mut rels = Vec::new();
        let mut paths = String::new();
        for file in crate::packet::packet_files(&self.git_dir) {
            let (Some(full), Some(rel)) = (
                file.to_str(),
                file.strip_prefix(&root).ok().and_then(|r| {
                    let parts: Option<Vec<&str>> = r.iter().map(|c| c.to_str()).collect();
                    parts.map(|p| p.join("/"))
                }),
            ) else {
                continue;
            };
            if full.contains(['\n', '\t', '"']) {
                continue;
            }
            paths.push_str(full);
            paths.push('\n');
            rels.push(rel);
        }
        if rels.is_empty() {
            return Ok(None);
        }
        let out = self.git_raw(
            &["hash-object", "-w", "--stdin-paths"],
            Some(paths.as_bytes()),
            &[],
        )?;
        let oids = String::from_utf8_lossy(&out);
        let mut info = String::new();
        for (rel, oid) in rels.iter().zip(oids.lines()) {
            info.push_str(&format!("100644 {oid}\t{rel}\n"));
        }
        let tmp = self
            .git_dir
            .join(format!("yonk-oplog-packets.{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let result = (|| {
            let env = [("GIT_INDEX_FILE", tmp.as_path())];
            self.git_raw(
                &["update-index", "--index-info"],
                Some(info.as_bytes()),
                &env,
            )?;
            let out = self.git_raw(&["write-tree"], None, &env)?;
            Ok(Some(String::from_utf8_lossy(&out).trim().to_owned()))
        })();
        let _ = std::fs::remove_file(&tmp);
        result
    }

    /// The commits the merge state names (MERGE_HEAD, ORIG_HEAD, ...), to
    /// keep them reachable from the op.
    fn state_commits(&self) -> Vec<String> {
        let mut out = Vec::new();
        for name in ["MERGE_HEAD", "ORIG_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
            let Ok(text) = std::fs::read_to_string(self.git_path(name)) else {
                continue;
            };
            for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let spec = format!("{line}^{{commit}}");
                if let Ok(oid) = self.git(&["rev-parse", "--verify", "-q", &spec]) {
                    out.push(oid.trim().to_owned());
                }
            }
        }
        out
    }

    /// Worktrees other than this one that have `branch` checked out.
    fn checked_out_elsewhere(&self, branch: &str) -> Result<Vec<String>> {
        let out = self.git(&["worktree", "list", "--porcelain"])?;
        let mut path = "";
        let mut found = Vec::new();
        for line in out.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = p;
            } else if line.strip_prefix("branch ") == Some(branch) && Path::new(path) != self.top {
                found.push(path.to_owned());
            }
        }
        Ok(found)
    }

    /// The op refs of this worktree, oldest first.
    fn ops(&self) -> Result<Vec<Op>> {
        let out = self.git(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(committerdate:unix)%00%(subject)",
            self.prefix.trim_end_matches('/'),
        ])?;
        let mut ops: Vec<Op> = out
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\0');
                let (refname, commit, time, subject) = (f.next()?, f.next()?, f.next()?, f.next()?);
                let seq = refname.strip_prefix(&self.prefix)?.parse().ok()?;
                Some(Op {
                    seq,
                    refname: refname.to_owned(),
                    commit: commit.to_owned(),
                    command: subject
                        .strip_prefix("yonk op: ")
                        .unwrap_or(subject)
                        .to_owned(),
                    time: time.parse().unwrap_or(0),
                })
            })
            .collect();
        ops.sort_by_key(|o| o.seq);
        Ok(ops)
    }

    fn delete_refs(&self, ops: &[Op]) -> Result<()> {
        if ops.is_empty() {
            return Ok(());
        }
        let input: String = ops
            .iter()
            .map(|o| format!("delete {} {}\n", o.refname, o.commit))
            .collect();
        self.git_raw(&["update-ref", "--stdin"], Some(input.as_bytes()), &[])?;
        Ok(())
    }

    fn read_blob(&self, spec: &str) -> Result<Option<Vec<u8>>> {
        match self.git_raw(&["cat-file", "blob", spec], None, &[]) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(_) => Ok(None),
        }
    }

    fn tree_of(&self, spec: &str) -> Result<String> {
        Ok(self
            .git(&["rev-parse", "--verify", "-q", spec])
            .map_err(|_| OplogError::Unrestorable(format!("op snapshot is missing `{spec}`")))?
            .trim()
            .to_owned())
    }
}

/// 64-bit FNV-1a: a stable hash (std's `DefaultHasher` may change).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A path component safe inside a ref name.
fn ref_safe(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() {
        "_".to_owned()
    } else {
        s
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Builds the op tree for the current state; returns (tree, worktree tree).
fn snapshot(repo: &Repo, head: &HeadState) -> Result<(String, String)> {
    let worktree = repo.snapshot_worktree()?;
    let refs = format!(
        "branch {}\nhead {}\nrebase {}\n",
        head.branch.as_deref().unwrap_or("-"),
        head.head.as_deref().unwrap_or("-"),
        u8::from(head.rebase)
    );
    let mut entries = vec![
        (
            "100644",
            "blob",
            repo.hash_blob(refs.as_bytes())?,
            "refs".to_owned(),
        ),
        ("040000", "tree", worktree.clone(), "worktree".to_owned()),
    ];
    let index = repo.git_path("index");
    match std::fs::read(&index) {
        Ok(bytes) => entries.push((
            "100644",
            "blob",
            repo.hash_blob(&bytes)?,
            "index".to_owned(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(OplogError::Io {
                path: index,
                source,
            })
        }
    }
    // Staged content that only the index names (a partial `git add -p`, the
    // stages of a conflict) is kept reachable here, so gc can't prune what
    // the raw index above points at.
    if let Some(objects) = repo.index_objects() {
        entries.push(("040000", "tree", objects, "index-objects".to_owned()));
    }
    let mut state = Vec::new();
    for name in STATE_FILES {
        let path = repo.git_path(name);
        match std::fs::read(&path) {
            Ok(bytes) => state.push((
                "100644",
                "blob",
                repo.hash_blob(&bytes)?,
                (*name).to_owned(),
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(OplogError::Io { path, source }),
        }
    }
    if !state.is_empty() {
        let refs: Vec<(&str, &str, &str, String)> = state
            .iter()
            .map(|(m, k, o, n)| (*m, *k, o.as_str(), n.clone()))
            .collect();
        entries.push(("040000", "tree", repo.mktree(&refs)?, "state".to_owned()));
    }
    if let Some(packets) = repo.packet_tree()? {
        entries.push(("040000", "tree", packets, "conflicts".to_owned()));
    }
    let run = repo.git_path(MERGE_RUN);
    match std::fs::read(&run) {
        Ok(bytes) => entries.push((
            "100644",
            "blob",
            repo.hash_blob(&bytes)?,
            "merge-run".to_owned(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(source) => return Err(OplogError::Io { path: run, source }),
    }
    let refs: Vec<(&str, &str, &str, String)> = entries
        .iter()
        .map(|(m, k, o, n)| (*m, *k, o.as_str(), n.clone()))
        .collect();
    Ok((repo.mktree(&refs)?, worktree))
}

/// Records the current state as an op named `command` before it runs.
/// Returns `None` when the state equals the latest op's (that op already
/// restores it, so the log doesn't fill with copies). Keeps [`KEEP`] ops.
pub fn record(dir: &Path, command: &str) -> Result<Option<Op>> {
    let repo = Repo::open(dir)?;
    record_in(&repo, command, true).map(|(op, _)| op)
}

/// After the command ran: drops `op` when the command changed nothing it
/// restores (it refused, or had nothing to do). Returns whether it dropped it.
pub fn discard_if_unchanged(dir: &Path, op: &Op) -> Result<bool> {
    let repo = Repo::open(dir)?;
    let head = repo.head_state()?;
    let (tree, _) = snapshot(&repo, &head)?;
    let recorded = repo.tree_of(&format!("{}^{{tree}}", op.commit))?;
    if tree != recorded {
        return Ok(false);
    }
    repo.delete_refs(std::slice::from_ref(op))?;
    Ok(true)
}

/// Records the current state; returns the op (`None` when `tidy` and the
/// latest op holds the same state) and the worktree tree. `tidy` also prunes
/// past [`KEEP`]; an undo records without it, so the op it restores can't
/// disappear underneath it.
fn record_in(repo: &Repo, command: &str, tidy: bool) -> Result<(Option<Op>, String)> {
    let head = repo.head_state()?;
    let (tree, worktree) = snapshot(repo, &head)?;
    let ops = repo.ops()?;
    if let Some(last) = ops.last().filter(|_| tidy) {
        let last_tree = repo.tree_of(&format!("{}^{{tree}}", last.commit))?;
        if last_tree == tree {
            return Ok((None, worktree));
        }
    }
    let mut parents: Vec<String> = head.head.iter().cloned().collect();
    for c in repo.state_commits() {
        if !parents.contains(&c) {
            parents.push(c);
        }
    }
    let mut args = vec!["commit-tree", tree.as_str()];
    for p in &parents {
        args.extend(["-p", p.as_str()]);
    }
    let message = format!("yonk op: {command}");
    args.extend(["-m", message.as_str()]);
    let commit = {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&repo.top)
            .args(&args)
            .env("GIT_AUTHOR_NAME", "yonk")
            .env("GIT_AUTHOR_EMAIL", "yonk@localhost")
            .env("GIT_COMMITTER_NAME", "yonk")
            .env("GIT_COMMITTER_EMAIL", "yonk@localhost")
            .stdin(Stdio::null());
        let out = cmd.output().map_err(|e| OplogError::Git {
            args: args.join(" "),
            stderr: e.to_string(),
        })?;
        if !out.status.success() {
            return Err(OplogError::Git {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            });
        }
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    // Create the next ref; `""` as the old value refuses an existing ref, so
    // two yonk commands racing in one worktree never overwrite each other.
    let mut seq = repo.ops()?.last().map_or(1, |o| o.seq + 1);
    let refname = loop {
        let refname = format!("{}{seq:06}", repo.prefix);
        match repo.git(&["update-ref", &refname, &commit, ""]) {
            Ok(_) => break refname,
            Err(e) if seq > 1_000_000 => return Err(e),
            Err(_) => seq += 1,
        }
    };
    let ops = repo.ops()?;
    if tidy && ops.len() > KEEP {
        repo.delete_refs(&ops[..ops.len() - KEEP])?;
    }
    Ok((
        Some(Op {
            seq,
            refname,
            commit,
            command: command.to_owned(),
            time: now(),
        }),
        worktree,
    ))
}

/// The worktree's ops, newest first.
pub fn list(dir: &Path) -> Result<Vec<Op>> {
    let repo = Repo::open(dir)?;
    let mut ops = repo.ops()?;
    ops.reverse();
    Ok(ops)
}

fn parse_refs(text: &str) -> Result<HeadState> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(' ') {
            map.insert(k, v);
        }
    }
    let field = |k: &str| -> Result<Option<String>> {
        match map.get(k) {
            None => Err(OplogError::Unrestorable(format!(
                "op snapshot has no `{k}`"
            ))),
            Some(&"-") => Ok(None),
            Some(v) => Ok(Some((*v).to_owned())),
        }
    };
    let branch = field("branch")?;
    if let Some(b) = &branch {
        if !b.starts_with("refs/heads/") {
            return Err(OplogError::Unrestorable(format!("op snapshot names `{b}`")));
        }
    }
    let head = field("head")?;
    if let Some(h) = &head {
        if h.len() < 40 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(OplogError::Unrestorable(format!("op snapshot head `{h}`")));
        }
    }
    Ok(HeadState {
        branch,
        head,
        rebase: field("rebase")?.as_deref() == Some("1"),
    })
}

/// What `yonk undo n` would change: restore the state recorded before the
/// `n`th most recent op (`n` = 1: the last one). Writes nothing but objects.
pub fn plan(dir: &Path, n: usize) -> Result<Plan> {
    let repo = Repo::open(dir)?;
    plan_in(&repo, n, None)
}

fn plan_in(repo: &Repo, n: usize, current_worktree: Option<String>) -> Result<Plan> {
    let mut ops = repo.ops()?;
    ops.reverse();
    if n == 0 || ops.len() < n {
        return Err(OplogError::TooFew {
            have: ops.len(),
            want: n.max(1),
        });
    }
    let undone: Vec<Op> = ops[..n].to_vec();
    let target = undone[n - 1].clone();
    let refs = repo
        .read_blob(&format!("{}:refs", target.commit))?
        .ok_or_else(|| OplogError::Unrestorable(format!("op {} has no `refs`", target.seq)))?;
    let to = parse_refs(&String::from_utf8_lossy(&refs))?;
    if to.rebase {
        return Err(OplogError::Unrestorable(format!(
            "op {} was recorded during a rebase; undo can't restore a rebase in progress",
            target.seq
        )));
    }
    let from = repo.head_state()?;
    let current = match current_worktree {
        Some(t) => t,
        None => repo.snapshot_worktree()?,
    };
    let target_tree = repo.tree_of(&format!("{}:worktree", target.commit))?;
    if let Some(b) = &to.branch {
        let elsewhere = repo.checked_out_elsewhere(b)?;
        if !elsewhere.is_empty() {
            return Err(OplogError::Unrestorable(format!(
                "`{}` is checked out in {}; undo would move it under that worktree",
                b.strip_prefix("refs/heads/").unwrap_or(b),
                elsewhere.join(", ")
            )));
        }
    }
    let raw = repo.git_raw(
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            &current,
            &target_tree,
        ],
        None,
        &[],
    )?;
    let mut files = Vec::new();
    let mut kept = Vec::new();
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    // Raw format: `:<old mode> <new mode> <old id> <new id> <status>`, path.
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let meta = String::from_utf8_lossy(meta);
        let mut f = meta.trim_start_matches(':').split(' ');
        let (old_mode, new_mode) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        let c = f.nth(2).and_then(|s| s.chars().next()).unwrap_or('M');
        let Ok(path) = String::from_utf8(path.to_vec()) else {
            return Err(OplogError::Unrestorable(format!(
                "`{}` is not a UTF-8 path; undo won't touch it",
                String::from_utf8_lossy(path)
            )));
        };
        // A nested repository or worktree (a gitlink) is never deleted or
        // replaced: its history isn't in the snapshot.
        if old_mode == "160000" || new_mode == "160000" {
            kept.push(path);
            continue;
        }
        files.push((c, path));
    }
    refuse_overwrites(&repo.top, &files)?;
    let index_changes = index_changes(repo, &target)?;
    let mut state_removed = Vec::new();
    let mut state_restored = Vec::new();
    for name in STATE_FILES {
        let now = std::fs::read(repo.git_path(name)).ok();
        let then = repo.read_blob(&format!("{}:state/{name}", target.commit))?;
        match (now, then) {
            (Some(_), None) => state_removed.push((*name).to_owned()),
            (a, Some(b)) if a.as_deref() != Some(b.as_slice()) => {
                state_restored.push((*name).to_owned())
            }
            _ => {}
        }
    }
    // The cross-file record, named with the state files. An op recorded
    // before it was snapshotted has none, so its undo clears the record.
    let now = std::fs::read(repo.git_path(MERGE_RUN)).ok();
    let then = repo.read_blob(&format!("{}:merge-run", target.commit))?;
    match (now, then) {
        (Some(_), None) => state_removed.push(MERGE_RUN.to_owned()),
        (a, Some(b)) if a.as_deref() != Some(b.as_slice()) => {
            state_restored.push(MERGE_RUN.to_owned())
        }
        _ => {}
    }
    let packets = packet_changes(repo, &target.commit)?;
    Ok(Plan {
        packets,
        quits_rebase: from.rebase,
        target,
        undone,
        from,
        to,
        files,
        kept,
        index_changes,
        state_removed,
        state_restored,
    })
}

/// Refuses an undo that would write over something the current snapshot
/// lacks: it is on disk but ignored (or a nested repository), so it would be
/// lost. `checkout-index -f` replaces a directory in the way with all it
/// holds, and a file in the way of a parent directory, so both are checked.
fn refuse_overwrites(top: &Path, files: &[(char, String)]) -> Result<()> {
    let removed: HashSet<&str> = files
        .iter()
        .filter(|(c, _)| *c == 'D')
        .map(|(_, p)| p.as_str())
        .collect();
    let refuse = |path: &str| {
        Err(OplogError::Unrestorable(format!(
            "undo would overwrite the ignored `{path}`; move it away first"
        )))
    };
    'files: for (_, path) in files.iter().filter(|(c, _)| *c == 'A') {
        for (i, _) in path.match_indices('/') {
            let parent = &path[..i];
            match std::fs::symlink_metadata(top.join(parent)) {
                Ok(m) if m.is_dir() => {}
                // A file or symlink where the directory was.
                Ok(_) if removed.contains(parent) => continue 'files,
                Ok(_) => return refuse(parent),
                Err(_) => continue 'files,
            }
        }
        let full = top.join(path);
        match std::fs::symlink_metadata(&full) {
            Err(_) => {}
            Ok(m) if m.is_dir() => {
                if !holds_only(&full, path, &removed)? {
                    return Err(OplogError::Unrestorable(format!(
                        "undo would replace the directory `{path}`, which holds ignored files; \
                         move it away first"
                    )));
                }
            }
            Ok(_) => return refuse(path),
        }
    }
    Ok(())
}

/// Whether every file under `dir` (`rel` from the top) is in `removed`.
/// Symlinks aren't followed.
fn holds_only(dir: &Path, rel: &str, removed: &HashSet<&str>) -> Result<bool> {
    let mut stack = vec![(dir.to_path_buf(), rel.to_owned())];
    while let Some((dir, rel)) = stack.pop() {
        for entry in std::fs::read_dir(&dir).map_err(io(&dir))? {
            let entry = entry.map_err(io(&dir))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Ok(false);
            };
            let rel = format!("{rel}/{name}");
            if entry.file_type().map_err(io(&dir))?.is_dir() {
                stack.push((entry.path(), rel));
            } else if !removed.contains(rel.as_str()) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether restoring `target`'s index changes what the index says. A refresh
/// rewrites only its cached stats, which is no change. An op whose index git
/// can't read is refused; when in doubt, the index changes.
fn index_changes(repo: &Repo, target: &Op) -> Result<bool> {
    let now = std::fs::read(repo.git_path("index")).ok();
    let then = repo.read_blob(&format!("{}:index", target.commit))?;
    if now == then {
        return Ok(false);
    }
    let Some(then) = then else {
        return Ok(true);
    };
    let then = repo.list_index(&then).map_err(|e| match e {
        OplogError::Git { stderr, .. } => OplogError::Unrestorable(format!(
            "op {} has an index git can't read: {stderr}",
            target.seq
        )),
        e => e,
    })?;
    let Some(now) = now.and_then(|bytes| repo.list_index(&bytes).ok()) else {
        return Ok(true);
    };
    // `<tag> <mode> <oid> <stage>\t<path>`
    let unmerged = |list: &[u8]| {
        list.split(|b| *b == 0).any(|e| {
            let meta = e.split(|b| *b == b'\t').next().unwrap_or(e);
            !meta.is_empty() && !meta.ends_with(b" 0")
        })
    };
    if now != then || unmerged(&now) {
        return Ok(true);
    }
    // `add -N` lists like a staged empty file, but isn't in the tree.
    let objects = repo
        .git(&[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{}:index-objects", target.commit),
        ])
        .ok()
        .map(|s| s.trim().to_owned());
    Ok(objects.is_none() || repo.index_objects() != objects)
}

/// The conflict packets an undo to op `commit` changes: the packets now
/// against the op's `conflicts` tree (none when it has no such tree).
fn packet_changes(repo: &Repo, commit: &str) -> Result<Vec<(char, String)>> {
    let now = repo.packet_tree()?;
    let then = repo
        .git(&[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{commit}:conflicts"),
        ])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if now.is_none() && then.is_none() {
        return Ok(Vec::new());
    }
    // The empty tree, in the repository's own hash (SHA-1 or SHA-256).
    let empty = repo.mktree(&[])?;
    let raw = repo.git_raw(
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-status",
            now.as_deref().unwrap_or(&empty),
            then.as_deref().unwrap_or(&empty),
        ],
        None,
        &[],
    )?;
    let mut out = Vec::new();
    let mut fields = raw.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let c = status.first().map_or('M', |b| char::from(*b));
        let c = if c == 'A' || c == 'D' { c } else { 'M' };
        out.push((c, String::from_utf8_lossy(path).into_owned()));
    }
    Ok(out)
}

/// Undoes the last `n` ops: records the current state as an `undo` op,
/// restores the state recorded before the `n`th most recent op and drops the
/// undone ops from the log. Returns the plan it carried out.
pub fn undo(dir: &Path, n: usize) -> Result<Plan> {
    let repo = Repo::open(dir)?;
    // Plan first, so a refused undo records nothing.
    let probe = plan_in(&repo, n, None)?;
    let (_, current) = record_in(&repo, "undo", false)?;
    // The `undo` op is now the newest; the `n` ops to undo follow it.
    let mut plan = plan_in(&repo, n + 1, Some(current))?;
    if plan.target.refname != probe.target.refname || plan.undone.is_empty() {
        return Err(OplogError::Unrestorable(
            "the op log changed while undoing; run `yonk undo --list`".into(),
        ));
    }
    plan.undone.remove(0);
    restore(&repo, &plan)?;
    repo.delete_refs(&plan.undone)?;
    Ok(plan)
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> OplogError + '_ {
    move |source| OplogError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn restore(repo: &Repo, plan: &Plan) -> Result<()> {
    let commit = &plan.target.commit;
    // 1. Abandon a rebase or sequencer in progress (what `--quit` does).
    for dir in ["rebase-merge", "rebase-apply", "sequencer"] {
        let p = repo.git_path(dir);
        if p.exists() {
            std::fs::remove_dir_all(&p).map_err(io(&p))?;
        }
    }
    // 2. The branch and HEAD.
    let to = &plan.to;
    match (&to.branch, &to.head) {
        (Some(b), Some(h)) => {
            repo.git(&["update-ref", "-m", "yonk undo", b, h])?;
            repo.git(&["symbolic-ref", "-m", "yonk undo", "HEAD", b])?;
        }
        (Some(b), None) => {
            if repo.git(&["rev-parse", "--verify", "-q", b]).is_ok() {
                repo.git(&["update-ref", "-d", b])?;
            }
            repo.git(&["symbolic-ref", "HEAD", b])?;
        }
        (None, Some(h)) => {
            repo.git(&["update-ref", "--no-deref", "-m", "yonk undo", "HEAD", h])?;
        }
        (None, None) => {
            return Err(OplogError::Unrestorable(
                "op snapshot has neither a branch nor a commit".into(),
            ))
        }
    }
    // 3. The worktree files.
    let mut write = Vec::new();
    for (status, path) in &plan.files {
        let full = repo.top.join(path);
        if !is_inside(&repo.top, &full) {
            return Err(OplogError::Unrestorable(format!("unsafe path `{path}`")));
        }
        match status {
            'D' => {
                remove_path(&full)?;
                prune_empty_dirs(&repo.top, full.parent());
            }
            _ => {
                // A type change (file to symlink) needs the old entry gone.
                if *status == 'T' {
                    remove_path(&full)?;
                }
                write.push(path.as_str());
            }
        }
    }
    if !write.is_empty() {
        let tmp = repo
            .git_dir
            .join(format!("yonk-undo-index.{}", std::process::id()));
        let result = (|| {
            let env = [("GIT_INDEX_FILE", tmp.as_path())];
            let tree = format!("{commit}:worktree");
            repo.git_raw(&["read-tree", &tree], None, &env)?;
            let mut input = Vec::new();
            for p in &write {
                input.extend_from_slice(p.as_bytes());
                input.push(0);
            }
            repo.git_raw(
                &["checkout-index", "-f", "-z", "--stdin"],
                Some(&input),
                &env,
            )?;
            Ok(())
        })();
        let _ = std::fs::remove_file(&tmp);
        result?;
    }
    // 4. The index, byte for byte.
    let index = repo.git_path("index");
    match repo.read_blob(&format!("{commit}:index"))? {
        Some(bytes) => {
            std::fs::write(&index, bytes).map_err(io(&index))?;
            // Git trusts an entry's cached stat only when it is older than
            // the index file. A new mtime would hide a same-size edit that
            // was "racily clean" when recorded, so date the index before
            // every entry: the refresh then compares contents. (Not 0, which
            // git takes for "no timestamp".)
            std::fs::File::options()
                .write(true)
                .open(&index)
                .and_then(|f| f.set_modified(UNIX_EPOCH + Duration::from_secs(1)))
                .map_err(io(&index))?;
        }
        None => remove_path(&index)?,
    }
    let _ = repo.git(&["update-index", "-q", "--unmerged", "--refresh"]);
    // 5. The merge state files.
    for name in STATE_FILES {
        let path = repo.git_path(name);
        match repo.read_blob(&format!("{commit}:state/{name}"))? {
            Some(bytes) => std::fs::write(&path, bytes).map_err(io(&path))?,
            None => remove_path(&path)?,
        }
    }
    // The merge's cross-file record, like the state files.
    let run = repo.git_path(MERGE_RUN);
    match repo.read_blob(&format!("{commit}:merge-run"))? {
        Some(bytes) => {
            if let Some(dir) = run.parent() {
                std::fs::create_dir_all(dir).map_err(io(dir))?;
            }
            std::fs::write(&run, bytes).map_err(io(&run))?
        }
        None => remove_path(&run)?,
    }
    // 6. The conflict packets: clear the stale ones, bring back the old.
    let root = repo.git_dir.join(crate::packet::DIR);
    for (status, rel) in &plan.packets {
        let safe = !rel.is_empty()
            && Path::new(rel)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !safe {
            return Err(OplogError::Unrestorable(format!(
                "unsafe packet path `{rel}`"
            )));
        }
        let file = root.join(rel);
        if *status == 'D' {
            match crate::packet::remove_packet(&repo.git_dir, &file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => return Err(OplogError::Io { path: file, source }),
            }
            continue;
        }
        let bytes = repo
            .read_blob(&format!("{commit}:conflicts/{rel}"))?
            .ok_or_else(|| OplogError::Unrestorable(format!("op snapshot lacks packet `{rel}`")))?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(io(dir))?;
        }
        std::fs::write(&file, bytes).map_err(io(&file))?;
    }
    Ok(())
}

/// Copies the index to `tmp` and gives the copy the index's mtime. Git
/// trusts a file's cached stat only when its entry is older than the index
/// file itself; a same-size edit within the index's mtime tick ("racily
/// clean") is re-read only because of that. A plain copy is newer, so git
/// would trust the stale stat and the snapshot would miss the edit.
fn copy_index(index: &Path, tmp: &Path) -> Result<()> {
    let err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| OplogError::Io { path, source }
    };
    let mtime = std::fs::metadata(index)
        .and_then(|m| m.modified())
        .map_err(err(index))?;
    std::fs::copy(index, tmp).map_err(err(index))?;
    std::fs::File::options()
        .write(true)
        .open(tmp)
        .and_then(|f| f.set_modified(mtime))
        .map_err(err(tmp))
}

fn is_inside(top: &Path, p: &Path) -> bool {
    p.starts_with(top)
        && !p
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

/// Removes a file or symlink (or a directory in its place); missing is fine.
fn remove_path(p: &Path) -> Result<()> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(p).map_err(io(p)),
        Ok(_) => std::fs::remove_file(p).map_err(io(p)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(OplogError::Io {
            path: p.to_path_buf(),
            source,
        }),
    }
}

/// Removes now-empty directories from `dir` up to (not including) `top`.
fn prune_empty_dirs(top: &Path, mut dir: Option<&Path>) {
    while let Some(d) = dir {
        if d == top || !d.starts_with(top) || std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(
            out.status.success() || args[0] == "merge",
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn repo(tag: &str) -> TempDir {
        let d = TempDir::new(tag);
        git(&d, &["init", "-q", "-b", "main"]);
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        git(&d, &["add", "."]);
        git(&d, &["commit", "-qm", "base"]);
        d
    }

    /// Everything an undo must put back.
    fn state(d: &Path) -> String {
        format!(
            "{}\n{}\n{}\n{}\n{}",
            git(d, &["symbolic-ref", "-q", "HEAD"]),
            git(d, &["rev-parse", "HEAD"]),
            git(d, &["status", "--porcelain=v2", "--untracked-files=all"]),
            git(d, &["ls-files", "-s"]),
            d.join(".git/MERGE_HEAD").exists()
        )
    }

    #[test]
    fn ref_safe_names() {
        assert_eq!(ref_safe("feat x.lock"), "feat_x_lock");
        assert_eq!(ref_safe(""), "_");
    }

    #[test]
    fn record_and_undo_a_commit_with_dirty_and_untracked_files() {
        let d = repo("oplog-commit");
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        std::fs::write(d.join("new.txt"), "untracked\n").unwrap();
        git(&d, &["add", "a.txt"]);
        let before = state(&d);
        record(&d, "save").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-qm", "saved"]);
        std::fs::write(d.join("later.txt"), "x\n").unwrap();
        let p = plan(&d, 1).unwrap();
        assert!(
            p.files.contains(&('D', "later.txt".to_owned())),
            "{:?}",
            p.files
        );
        undo(&d, 1).unwrap();
        assert_eq!(state(&d), before);
        assert_eq!(
            std::fs::read_to_string(d.join("new.txt")).unwrap(),
            "untracked\n"
        );
        // The undo is an op itself: undoing it again brings the commit back.
        let ops = list(&d).unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].command, "undo");
        undo(&d, 1).unwrap();
        assert_eq!(git(&d, &["log", "-1", "--format=%s"]), "saved");
        assert!(d.join("later.txt").exists());
    }

    #[test]
    fn a_conflicted_merge_comes_back_conflicted() {
        let d = repo("oplog-merge");
        git(&d, &["checkout", "-qb", "other"]);
        std::fs::write(d.join("a.txt"), "theirs\n").unwrap();
        git(&d, &["commit", "-qam", "theirs"]);
        git(&d, &["checkout", "-q", "main"]);
        std::fs::write(d.join("a.txt"), "ours\n").unwrap();
        git(&d, &["commit", "-qam", "ours"]);
        git(&d, &["merge", "-q", "other"]);
        assert!(d.join(".git/MERGE_HEAD").exists());
        let conflicted = state(&d);
        record(&d, "resolve").unwrap();
        std::fs::write(d.join("a.txt"), "fixed\n").unwrap();
        git(&d, &["add", "a.txt"]);
        git(&d, &["commit", "-qm", "merged"]);
        undo(&d, 1).unwrap();
        assert_eq!(state(&d), conflicted);
        assert!(git(&d, &["ls-files", "-u"]).contains("a.txt"));
    }

    fn packet(d: &Path, rel: &str) -> PathBuf {
        d.join(".git").join(crate::packet::DIR).join(rel)
    }

    fn write_packet(d: &Path, rel: &str, body: &str) {
        let f = packet(d, rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, body).unwrap();
    }

    #[test]
    fn undo_clears_a_packet_the_old_state_lacks_and_redo_brings_it_back() {
        let d = repo("oplog-packet-clear");
        record(&d, "sync").unwrap();
        // The command's merge conflicted and the driver wrote a packet.
        std::fs::write(d.join("a.txt"), "conflicted\n").unwrap();
        write_packet(&d, "src/m.py.json", "{\"path\":\"src/m.py\"}");
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.packets, vec![('D', "src/m.py.json".to_owned())]);
        assert!(!p.is_noop());
        undo(&d, 1).unwrap();
        assert!(!packet(&d, "src/m.py.json").exists());
        // The emptied directories go too, so nothing stale is left.
        assert!(!packet(&d, "src").exists());
        // Undoing the undo restores the packet byte for byte.
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.packets, vec![('A', "src/m.py.json".to_owned())]);
        undo(&d, 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(packet(&d, "src/m.py.json")).unwrap(),
            "{\"path\":\"src/m.py\"}"
        );
    }

    #[test]
    fn undo_restores_packets_a_command_removed_or_rewrote() {
        let d = repo("oplog-packet-restore");
        write_packet(&d, "a.txt.json", "old a");
        write_packet(&d, "deep/dir/b.go.json", "old b");
        record(&d, "resolve").unwrap();
        // `resolve` drops one packet and a new conflict rewrites the other.
        crate::packet::remove_packet(&d.join(".git"), &packet(&d, "deep/dir/b.go.json")).unwrap();
        write_packet(&d, "a.txt.json", "new a");
        let mut p = plan(&d, 1).unwrap().packets;
        p.sort();
        assert_eq!(
            p,
            vec![
                ('A', "deep/dir/b.go.json".to_owned()),
                ('M', "a.txt.json".to_owned())
            ]
        );
        undo(&d, 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(packet(&d, "a.txt.json")).unwrap(),
            "old a"
        );
        assert_eq!(
            std::fs::read_to_string(packet(&d, "deep/dir/b.go.json")).unwrap(),
            "old b"
        );
        // Packets are part of the state: unchanged packets mean an unchanged op.
        let op = record(&d, "sync").unwrap().unwrap();
        assert!(discard_if_unchanged(&d, &op).unwrap());
        let op = record(&d, "sync").unwrap().unwrap();
        write_packet(&d, "c.py.json", "c");
        assert!(!discard_if_unchanged(&d, &op).unwrap());
    }

    #[test]
    fn undo_clears_or_restores_the_merge_run_record() {
        let d = repo("oplog-merge-run");
        let run = d.join(".git").join(MERGE_RUN);
        record(&d, "sync").unwrap();
        // The command's merge wrote a cross-file record.
        std::fs::create_dir_all(run.parent().unwrap()).unwrap();
        std::fs::write(&run, "key k\nlink a.go b.go\n").unwrap();
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.state_removed, vec![MERGE_RUN.to_owned()]);
        assert!(!p.is_noop());
        undo(&d, 1).unwrap();
        assert!(!run.exists(), "undo leaves no record of the undone merge");
        // Undoing the undo brings it back byte for byte.
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.state_restored, vec![MERGE_RUN.to_owned()]);
        undo(&d, 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&run).unwrap(),
            "key k\nlink a.go b.go\n"
        );
        // A rewritten record is restored to the op's.
        record(&d, "resolve").unwrap();
        std::fs::write(&run, "key other\n").unwrap();
        assert_eq!(
            plan(&d, 1).unwrap().state_restored,
            vec![MERGE_RUN.to_owned()]
        );
        undo(&d, 1).unwrap();
        assert_eq!(
            std::fs::read_to_string(&run).unwrap(),
            "key k\nlink a.go b.go\n"
        );
        // The record is part of the state: unchanged means an unchanged op.
        let op = record(&d, "sync").unwrap().unwrap();
        assert!(discard_if_unchanged(&d, &op).unwrap());
        let op = record(&d, "sync").unwrap().unwrap();
        std::fs::write(&run, "key new\n").unwrap();
        assert!(!discard_if_unchanged(&d, &op).unwrap());
    }

    #[test]
    fn plan_changes_nothing_and_too_few_ops_is_an_error() {
        let d = repo("oplog-plan");
        assert!(matches!(
            plan(&d, 1),
            Err(OplogError::TooFew { have: 0, .. })
        ));
        record(&d, "save").unwrap();
        std::fs::write(d.join("a.txt"), "changed\n").unwrap();
        let before = state(&d);
        let refs = git(&d, &["for-each-ref"]);
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.files, vec![('M', "a.txt".to_owned())]);
        assert_eq!(state(&d), before);
        assert_eq!(git(&d, &["for-each-ref"]), refs);
        assert!(matches!(
            plan(&d, 2),
            Err(OplogError::TooFew { have: 1, want: 2 })
        ));
    }

    #[test]
    fn keeps_the_last_fifty_and_replaces_identical_states() {
        let d = repo("oplog-prune");
        record(&d, "save").unwrap();
        record(&d, "sync").unwrap();
        let ops = list(&d).unwrap();
        assert_eq!(ops.len(), 1, "same state twice is one op");
        assert_eq!(ops[0].command, "save");
        for i in 0..KEEP + 3 {
            std::fs::write(d.join("a.txt"), format!("{i}\n")).unwrap();
            record(&d, "save").unwrap();
        }
        let ops = list(&d).unwrap();
        assert_eq!(ops.len(), KEEP);
        assert!(ops.windows(2).all(|w| w[0].seq > w[1].seq), "newest first");
    }

    #[test]
    fn an_op_that_changed_nothing_is_dropped() {
        let d = repo("oplog-discard");
        let op = record(&d, "sync").unwrap().unwrap();
        assert!(discard_if_unchanged(&d, &op).unwrap());
        assert!(list(&d).unwrap().is_empty());
        let op = record(&d, "save").unwrap().unwrap();
        // Change size so mtime need not advance. a_racily_clean_edit_is_still_seen covers same-size edits.
        std::fs::write(d.join("a.txt"), "changed\n").unwrap();
        assert!(!discard_if_unchanged(&d, &op).unwrap());
        assert_eq!(list(&d).unwrap().len(), 1);
    }

    /// The flake behind yonk-0uh6, made deterministic: a same-size edit
    /// with the same mtime as the index ("racily clean") must still be seen.
    /// Git re-reads such files only while the index file's own mtime is not
    /// older than the entry's, so the snapshot's index copy must keep it.
    #[test]
    fn a_racily_clean_edit_is_still_seen() {
        let d = repo("oplog-racy");
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(100);
        let touch = |p: &Path| {
            std::fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(t)
                .unwrap();
        };
        touch(&d.join("a.txt"));
        git(&d, &["add", "a.txt"]);
        touch(&d.join(".git/index"));
        let op = record(&d, "save").unwrap().unwrap();
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        touch(&d.join("a.txt"));
        assert!(!discard_if_unchanged(&d, &op).unwrap());
        let again = record(&d, "save").unwrap().unwrap();
        assert_eq!(
            git(
                &d,
                &[
                    "cat-file",
                    "-p",
                    &format!("{}:worktree/a.txt", again.commit)
                ]
            ),
            "two"
        );
    }

    #[test]
    fn a_nested_repo_is_never_deleted() {
        let d = repo("oplog-nested");
        record(&d, "save").unwrap();
        let nested = d.join("nested");
        std::fs::create_dir(&nested).unwrap();
        git(&nested, &["init", "-q", "-b", "main"]);
        std::fs::write(nested.join("n.txt"), "n\n").unwrap();
        git(&nested, &["add", "."]);
        git(&nested, &["commit", "-qm", "n"]);
        let p = plan(&d, 1).unwrap();
        assert_eq!(p.kept, vec!["nested".to_owned()]);
        assert!(p.files.is_empty(), "{:?}", p.files);
        undo(&d, 1).unwrap();
        assert!(nested.join(".git").exists() && nested.join("n.txt").exists());
    }

    #[test]
    fn an_ignored_file_in_the_way_is_refused() {
        let d = repo("oplog-ignored");
        std::fs::write(d.join("gen.txt"), "tracked\n").unwrap();
        git(&d, &["add", "gen.txt"]);
        record(&d, "save").unwrap();
        git(&d, &["rm", "-q", "--cached", "gen.txt"]);
        std::fs::write(d.join(".git/info/exclude"), "gen.txt\n").unwrap();
        std::fs::write(d.join("gen.txt"), "ignored and precious\n").unwrap();
        assert!(matches!(plan(&d, 1), Err(OplogError::Unrestorable(m)) if m.contains("gen.txt")));
        assert_eq!(
            std::fs::read_to_string(d.join("gen.txt")).unwrap(),
            "ignored and precious\n"
        );
    }

    #[test]
    fn worktrees_keep_their_own_logs() {
        let d = repo("oplog-wt");
        let wt = d
            .join("..")
            .join(format!("{}-wt", d.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&wt);
        git(
            &d,
            &["worktree", "add", "-q", "-b", "w1", wt.to_str().unwrap()],
        );
        record(&wt, "save").unwrap();
        assert_eq!(list(&wt).unwrap().len(), 1);
        assert!(
            list(&d).unwrap().is_empty(),
            "the main worktree's log is separate"
        );
        // A branch checked out in the other worktree is never moved.
        git(&wt, &["switch", "-q", "--detach"]);
        git(&d, &["switch", "-q", "w1"]);
        let e = plan(&wt, 1).unwrap_err();
        assert!(e.to_string().contains("checked out in"), "{e}");
        git(&d, &["switch", "-q", "main"]);
        // A worktree recreated under the same name doesn't inherit the log.
        git(&d, &["worktree", "remove", "--force", wt.to_str().unwrap()]);
        let wt2 = wt.with_file_name(format!("{}-2", wt.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&wt2);
        std::fs::create_dir_all(&wt2).unwrap();
        let again = wt2.join(wt.file_name().unwrap());
        git(
            &d,
            &["worktree", "add", "-q", "-b", "w2", again.to_str().unwrap()],
        );
        assert!(list(&again).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&wt2);
        let _ = std::fs::remove_dir_all(&wt);
    }

    #[test]
    fn staged_only_content_stays_reachable() {
        let d = repo("oplog-staged");
        std::fs::write(d.join("a.txt"), "staged\n").unwrap();
        git(&d, &["add", "a.txt"]);
        std::fs::write(d.join("a.txt"), "worktree\n").unwrap();
        let op = record(&d, "save").unwrap().unwrap();
        let staged = git(&d, &["rev-parse", ":a.txt"]);
        let objects = git(
            &d,
            &["ls-tree", "-r", &format!("{}:index-objects", op.commit)],
        );
        assert!(objects.contains(&staged), "{objects}");
    }

    #[test]
    fn not_a_repo() {
        let d = TempDir::new("oplog-none");
        assert!(matches!(record(&d, "save"), Err(OplogError::NotARepo)));
    }

    fn set_mtime(p: &Path, t: SystemTime) {
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    /// Undo rewrites the index, so its mtime is new. A same-size edit with
    /// the mtime of its index entry was visible only through the old one.
    #[test]
    fn a_racily_clean_edit_is_still_seen_after_an_undo() {
        let d = repo("oplog-racy-undo");
        git(&d, &["config", "core.trustctime", "false"]);
        let t = SystemTime::now() - Duration::from_secs(100);
        set_mtime(&d.join("a.txt"), t);
        git(&d, &["add", "a.txt"]);
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        set_mtime(&d.join("a.txt"), t);
        set_mtime(&d.join(".git/index"), t);
        record(&d, "save").unwrap();
        std::fs::write(d.join("b.txt"), "b\n").unwrap();
        git(&d, &["add", "b.txt"]);
        undo(&d, 1).unwrap();
        assert_eq!(git(&d, &["status", "--porcelain"]), "M a.txt");
        let op = record(&d, "save").unwrap().unwrap();
        let spec = format!("{}:worktree/a.txt", op.commit);
        assert_eq!(git(&d, &["cat-file", "-p", &spec]), "two");
    }

    #[test]
    fn a_stat_only_index_refresh_is_a_noop() {
        let d = repo("oplog-stat-only");
        record(&d, "save").unwrap();
        let index = std::fs::read(d.join(".git/index")).unwrap();
        std::fs::write(d.join("a.txt"), "one\n").unwrap();
        let t = SystemTime::now() - Duration::from_secs(100);
        set_mtime(&d.join("a.txt"), t);
        git(&d, &["add", "a.txt"]);
        assert_ne!(std::fs::read(d.join(".git/index")).unwrap(), index);
        let p = plan(&d, 1).unwrap();
        assert!(p.is_noop(), "{p:?}");
    }

    #[test]
    fn index_changes_the_listing_hides_are_still_changes() {
        // `add -N` and a staged empty file list the same.
        let d = repo("oplog-intent");
        std::fs::write(d.join("e.txt"), "").unwrap();
        git(&d, &["add", "-N", "e.txt"]);
        record(&d, "save").unwrap();
        git(&d, &["add", "e.txt"]);
        assert!(plan(&d, 1).unwrap().index_changes);
        // So does a flag, but for the tag `-v` prints.
        let d = repo("oplog-assume");
        record(&d, "save").unwrap();
        git(&d, &["update-index", "--assume-unchanged", "a.txt"]);
        assert!(plan(&d, 1).unwrap().index_changes);
    }

    #[test]
    fn a_garbage_index_in_the_snapshot_is_refused_before_anything_changes() {
        let d = repo("oplog-bad-index");
        let op = record(&d, "save").unwrap().unwrap();
        std::fs::write(d.join("bad"), "not an index").unwrap();
        let blob = git(&d, &["hash-object", "-w", "bad"]);
        std::fs::remove_file(d.join("bad")).unwrap();
        let tree = git(&d, &["ls-tree", &op.commit]);
        let old = git(&d, &["rev-parse", &format!("{}:index", op.commit)]);
        std::fs::write(d.join(".git/tree"), tree.replace(&old, &blob) + "\n").unwrap();
        let out = Command::new("git")
            .arg("-C")
            .arg(&*d)
            .arg("mktree")
            .stdin(std::fs::File::open(d.join(".git/tree")).unwrap())
            .output()
            .unwrap();
        let tree = String::from_utf8(out.stdout).unwrap();
        let commit = git(&d, &["commit-tree", "-m", "yonk op: save", tree.trim()]);
        git(&d, &["update-ref", &op.refname, &commit]);
        std::fs::write(d.join("a.txt"), "two\n").unwrap();
        let before = state(&d);
        assert!(matches!(undo(&d, 1), Err(OplogError::Unrestorable(m)) if m.contains("index")));
        assert_eq!(state(&d), before);
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "two\n");
        assert_eq!(list(&d).unwrap().len(), 1);
    }

    #[test]
    fn a_file_that_became_a_directory_comes_back() {
        let d = repo("oplog-dir-swap");
        std::fs::write(d.join("p"), "file\n").unwrap();
        record(&d, "save").unwrap();
        std::fs::remove_file(d.join("p")).unwrap();
        std::fs::create_dir_all(d.join("p/deep")).unwrap();
        std::fs::write(d.join("p/q"), "q\n").unwrap();
        std::fs::write(d.join("p/deep/r"), "r\n").unwrap();
        undo(&d, 1).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("p")).unwrap(), "file\n");
        undo(&d, 1).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("p/q")).unwrap(), "q\n");
        assert_eq!(std::fs::read_to_string(d.join("p/deep/r")).unwrap(), "r\n");
    }

    #[test]
    fn a_directory_holding_an_ignored_file_is_not_replaced() {
        let d = repo("oplog-dir-ignored");
        std::fs::write(d.join(".git/info/exclude"), "*.ign\n").unwrap();
        std::fs::write(d.join("p"), "file\n").unwrap();
        record(&d, "save").unwrap();
        std::fs::remove_file(d.join("p")).unwrap();
        std::fs::create_dir_all(d.join("p/deep")).unwrap();
        std::fs::write(d.join("p/q"), "q\n").unwrap();
        std::fs::write(d.join("p/deep/x.ign"), "precious\n").unwrap();
        assert!(matches!(undo(&d, 1), Err(OplogError::Unrestorable(m)) if m.contains("`p`")));
        assert_eq!(
            std::fs::read_to_string(d.join("p/deep/x.ign")).unwrap(),
            "precious\n"
        );
        assert_eq!(std::fs::read_to_string(d.join("p/q")).unwrap(), "q\n");
    }

    #[test]
    fn an_ignored_file_where_a_directory_was_is_refused() {
        let d = repo("oplog-ignored-parent");
        std::fs::create_dir(d.join("out")).unwrap();
        std::fs::write(d.join("out/b.txt"), "b\n").unwrap();
        record(&d, "save").unwrap();
        std::fs::remove_dir_all(d.join("out")).unwrap();
        std::fs::write(d.join(".git/info/exclude"), "out\n").unwrap();
        std::fs::write(d.join("out"), "precious\n").unwrap();
        assert!(matches!(undo(&d, 1), Err(OplogError::Unrestorable(m)) if m.contains("`out`")));
        assert_eq!(
            std::fs::read_to_string(d.join("out")).unwrap(),
            "precious\n"
        );
    }
}
