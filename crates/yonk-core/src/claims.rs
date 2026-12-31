//! Claim board storage. Owned by `swarm/seed/090-claim-board.md`.
//!
//! Agents announce the files and symbols they are about to edit, so other
//! agents can avoid them. The board is a JSON file (`yonk/claims.json` under
//! the repo's common git dir), shared by every worktree of the repo. Writes
//! are serialized by a lock file, with waiters queued on an OS lock where
//! there is one (see [`crate::file_lock`]), and are atomic (write a temp file, rename).

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::file_lock::{Lock, LockError};
use crate::parse::same_name;

/// Default claim lifetime: two hours.
pub const DEFAULT_TTL_SECS: u64 = 2 * 60 * 60;

/// Errors from the claim board.
#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("claim board I/O on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("claim board {path} is not valid JSON: {source}")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("timed out waiting for the claim board lock {0}")]
    LockTimeout(PathBuf),
    #[error("invalid target {0:?}: expected <path> or <path>::<symbol>")]
    BadTarget(String),
    #[error("invalid duration {0:?}: expected e.g. 90s, 30m, 2h or 1d")]
    BadDuration(String),
    #[error("invalid intent {0:?}: expected replace, extend, remove or read")]
    BadIntent(String),
}

fn io_err(path: &Path) -> impl FnOnce(std::io::Error) -> ClaimError + '_ {
    move |source| ClaimError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// A file, optionally narrowed to one symbol: `<path>` or `<path>::<symbol>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: String,
    pub symbol: Option<String>,
}

impl Target {
    /// Parse `<path>` or `<path>::<symbol>`. The path is normalized, so that
    /// every spelling of a file overlaps the others: backslashes become
    /// slashes, and `.` and empty segments before the last one are dropped
    /// (`./a.rs`, `src//a.rs`, `src/./a.rs`). A leading `/` and a trailing
    /// one are kept, and `..` is not resolved.
    pub fn parse(s: &str) -> Result<Self, ClaimError> {
        let (path, symbol) = match s.split_once("::") {
            Some((p, sym)) => (p, Some(sym)),
            None => (s, None),
        };
        let path = normalize_path(path);
        if path.is_empty() || symbol.is_some_and(|s| s.is_empty()) {
            return Err(ClaimError::BadTarget(s.to_string()));
        }
        Ok(Target {
            path,
            symbol: symbol.map(str::to_string),
        })
    }

    /// True when two targets cover some common code: the paths match and
    /// either symbol is unset or both symbols match, in any spelling of a
    /// member's name (`C.'k'` and `C.k`).
    pub fn overlaps(&self, other: &Target) -> bool {
        self.path == other.path
            && match (&self.symbol, &other.symbol) {
                (Some(a), Some(b)) => same_name(&self.path, a, b),
                _ => true,
            }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.symbol {
            Some(sym) => write!(f, "{}::{sym}", self.path),
            None => f.write_str(&self.path),
        }
    }
}

fn normalize_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    let (dirs, last) = p.rsplit_once('/').unwrap_or(("", &p));
    let mut out = String::with_capacity(p.len());
    if p.starts_with('/') {
        out.push('/');
    }
    for dir in dirs.split('/').filter(|d| !matches!(*d, "" | ".")) {
        out.push_str(dir);
        out.push('/');
    }
    // Verbatim, even when empty: without its trailing slash, `a:/` before
    // `::f` would print as `a:::f`, which parses as another target.
    out.push_str(last);
    out
}

/// What an agent plans to do with the code it claims. Clashing plans are
/// caught before any code exists: see [`Intent::clashes_with`].
///
/// Claims written before intents existed have no `intent` field; they load
/// as [`Intent::Replace`], the most exclusive plan, so an old claim keeps
/// blocking every writer as it did before. An intent name this version does
/// not know (written by a newer yonk) also loads as `Replace`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Intent {
    /// Add to the target (new functions, cases, fields) without rewriting
    /// what is there.
    Extend,
    /// Delete the target.
    Remove,
    /// Only read the target, e.g. to call it or copy its shape.
    Read,
    /// Rewrite the target's existing code. Last, because serde's catch-all
    /// for unknown names must be the last variant.
    #[default]
    #[serde(other)]
    Replace,
}

impl Intent {
    /// Every intent, in a fixed order.
    pub const ALL: [Intent; 4] = [
        Intent::Replace,
        Intent::Extend,
        Intent::Remove,
        Intent::Read,
    ];

    /// Parse `replace`, `extend`, `remove` or `read` (case-insensitive).
    pub fn parse(s: &str) -> Result<Self, ClaimError> {
        Intent::ALL
            .into_iter()
            .find(|i| s.trim().eq_ignore_ascii_case(i.as_str()))
            .ok_or_else(|| ClaimError::BadIntent(s.to_string()))
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Intent::Replace => "replace",
            Intent::Extend => "extend",
            Intent::Remove => "remove",
            Intent::Read => "read",
        }
    }

    /// True when two agents with these intents on overlapping targets would
    /// step on each other. Symmetric. Reads never clash with anything;
    /// extend+extend is compatible (both only add); replace or remove
    /// against any writer (replace, extend, remove) is a clash.
    pub fn clashes_with(self, other: Intent) -> bool {
        use Intent::*;
        !matches!((self, other), (Read, _) | (_, Read) | (Extend, Extend))
    }
}

impl std::fmt::Display for Intent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Intent {
    type Err = ClaimError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Intent::parse(s)
    }
}

/// One agent's claim on a file or symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    pub agent: String,
    pub branch: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// What the agent plans to do. Missing in old boards: reads as `Replace`.
    #[serde(default)]
    pub intent: Intent,
    /// Unix seconds.
    pub created_at: u64,
    pub ttl_secs: u64,
}

impl Claim {
    pub fn target(&self) -> Target {
        Target {
            path: self.path.clone(),
            symbol: self.symbol.clone(),
        }
    }

    /// Unix second at which the claim stops being live.
    pub fn expires_at(&self) -> u64 {
        self.created_at.saturating_add(self.ttl_secs)
    }

    pub fn is_expired(&self, now: u64) -> bool {
        now >= self.expires_at()
    }

    fn overlaps(&self, t: &Target) -> bool {
        self.path == t.path
            && match (&self.symbol, &t.symbol) {
                (Some(a), Some(b)) => same_name(&self.path, a, b),
                _ => true,
            }
    }

    /// True when this claim, held by another agent, clashes with a plan to
    /// do `intent` on any of `targets`: a target overlaps and the intents
    /// clash. Ownership (same agent) is the caller's check.
    pub fn clashes(&self, targets: &[Target], intent: Intent) -> bool {
        self.intent.clashes_with(intent) && targets.iter().any(|t| self.overlaps(t))
    }
}

/// The on-disk format.
#[derive(Debug, Default, Serialize, Deserialize)]
struct BoardFile {
    version: u32,
    claims: Vec<Claim>,
}

/// Result of [`Board::claim`].
#[derive(Debug, Default)]
pub struct ClaimReport {
    /// Live claims by other agents that overlap a requested target with a
    /// clashing intent (see [`Intent::clashes_with`]).
    pub conflicts: Vec<Claim>,
    /// Whether the new claims were written. False only when there were
    /// conflicts and `force` was not set.
    pub written: bool,
}

/// The shared claim board of one repository.
#[derive(Debug, Clone)]
pub struct Board {
    file: PathBuf,
}

impl Board {
    /// The board for a repo whose common git dir is `git_common_dir`
    /// (`git rev-parse --git-common-dir`): `<dir>/yonk/claims.json`.
    pub fn for_git_dir(git_common_dir: &Path) -> Self {
        Self::at(git_common_dir.join("yonk").join("claims.json"))
    }

    /// A board stored at an explicit file path.
    pub fn at(file: PathBuf) -> Self {
        Board { file }
    }

    pub fn path(&self) -> &Path {
        &self.file
    }

    /// Live claims at `now` by agents other than `agent` that clash with a
    /// plan to do `intent` on `target` (what `yonk who --intent` shows).
    pub fn clashes(
        &self,
        agent: &str,
        target: &Target,
        intent: Intent,
        now: u64,
    ) -> Result<Vec<Claim>, ClaimError> {
        let targets = std::slice::from_ref(target);
        Ok(self
            .who(Some(target), now)?
            .into_iter()
            .filter(|c| c.agent != agent && c.clashes(targets, intent))
            .collect())
    }

    /// Live claims at `now`, optionally only those overlapping `filter`.
    pub fn who(&self, filter: Option<&Target>, now: u64) -> Result<Vec<Claim>, ClaimError> {
        let board = self.load()?;
        Ok(board
            .claims
            .into_iter()
            .filter(|c| !c.is_expired(now) && filter.map_or(true, |t| c.overlaps(t)))
            .collect())
    }

    /// Claim `targets` for `agent` on `branch` with [`Intent::Replace`].
    /// See [`Board::claim_with_intent`].
    pub fn claim(
        &self,
        agent: &str,
        branch: &str,
        targets: &[Target],
        ttl_secs: u64,
        force: bool,
        now: u64,
    ) -> Result<ClaimReport, ClaimError> {
        self.claim_with_intent(
            agent,
            branch,
            targets,
            Intent::Replace,
            ttl_secs,
            force,
            now,
        )
    }

    /// Claim `targets` for `agent` on `branch`, planning `intent`. Live
    /// claims by other agents that overlap a target with a clashing intent
    /// are reported; unless `force` is set they block the write. Re-claiming
    /// a target the agent already holds refreshes it (and sets its intent);
    /// a target given twice is claimed once.
    /// Expired claims are pruned on every write.
    #[allow(clippy::too_many_arguments)]
    pub fn claim_with_intent(
        &self,
        agent: &str,
        branch: &str,
        targets: &[Target],
        intent: Intent,
        ttl_secs: u64,
        force: bool,
        now: u64,
    ) -> Result<ClaimReport, ClaimError> {
        self.update(|claims| {
            claims.retain(|c| !c.is_expired(now));
            let conflicts: Vec<Claim> = claims
                .iter()
                .filter(|c| c.agent != agent && c.clashes(targets, intent))
                .cloned()
                .collect();
            if !conflicts.is_empty() && !force {
                return (
                    false,
                    ClaimReport {
                        conflicts,
                        written: false,
                    },
                );
            }
            claims.retain(|c| !(c.agent == agent && targets.contains(&c.target())));
            // A target given twice (`a.rs ./a.rs`) is one claim.
            let distinct = targets.iter().enumerate();
            let distinct = distinct.filter(|(i, t)| !targets[..*i].contains(t));
            claims.extend(distinct.map(|(_, t)| Claim {
                agent: agent.to_string(),
                branch: branch.to_string(),
                path: t.path.clone(),
                symbol: t.symbol.clone(),
                intent,
                created_at: now,
                ttl_secs,
            }));
            (
                true,
                ClaimReport {
                    conflicts,
                    written: true,
                },
            )
        })
    }

    /// Release `agent`'s claims on `targets` (all of its claims when
    /// `targets` is empty). A target releases the agent's claims it overlaps,
    /// so releasing `a.rs` also drops `a.rs::f`. Returns how many were removed.
    pub fn release(&self, agent: &str, targets: &[Target], now: u64) -> Result<usize, ClaimError> {
        self.update(|claims| {
            claims.retain(|c| !c.is_expired(now));
            let before = claims.len();
            claims.retain(|c| {
                !(c.agent == agent && (targets.is_empty() || targets.iter().any(|t| c.overlaps(t))))
            });
            let removed = before - claims.len();
            (removed > 0, removed)
        })
    }

    fn load(&self) -> Result<BoardFile, ClaimError> {
        match fs::read(&self.file) {
            Ok(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Ok(BoardFile::default()),
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|source| ClaimError::Corrupt {
                path: self.file.clone(),
                source,
            }),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(BoardFile::default()),
            Err(e) => Err(io_err(&self.file)(e)),
        }
    }

    /// Read-modify-write under the lock. `f` returns whether to write.
    fn update<R>(&self, f: impl FnOnce(&mut Vec<Claim>) -> (bool, R)) -> Result<R, ClaimError> {
        let dir = self.file.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(io_err(dir))?;
        let _lock = Lock::acquire(&self.file)?;
        let mut board = self.load()?;
        let (write, result) = f(&mut board.claims);
        if write {
            board.version = 1;
            self.write_atomic(&board)?;
        }
        Ok(result)
    }

    fn write_atomic(&self, board: &BoardFile) -> Result<(), ClaimError> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let tmp = self.file.with_extension(format!(
            "json.tmp.{}.{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let json = serde_json::to_vec_pretty(board).map_err(|source| ClaimError::Corrupt {
            path: self.file.clone(),
            source,
        })?;
        let res = (|| {
            let mut f = File::create(&tmp)?;
            f.write_all(&json)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            fs::rename(&tmp, &self.file)
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res.map_err(io_err(&self.file))
    }
}

impl From<LockError> for ClaimError {
    fn from(e: LockError) -> Self {
        match e {
            LockError::Timeout(path) => ClaimError::LockTimeout(path),
            LockError::Io { path, source } => ClaimError::Io { path, source },
        }
    }
}

/// Current time in Unix seconds.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Parse a duration such as `90s`, `30m`, `2h`, `1d` or a bare number of
/// seconds, into seconds. Zero is rejected.
pub fn parse_duration(s: &str) -> Result<u64, ClaimError> {
    let bad = || ClaimError::BadDuration(s.to_string());
    let t = s.trim();
    let (num, mult) = match t.char_indices().last() {
        Some((i, 's')) => (&t[..i], 1),
        Some((i, 'm')) => (&t[..i], 60),
        Some((i, 'h')) => (&t[..i], 3600),
        Some((i, 'd')) => (&t[..i], 86_400),
        _ => (t, 1),
    };
    let n: u64 = num.parse().map_err(|_| bad())?;
    match n.checked_mul(mult) {
        Some(0) | None => Err(bad()),
        Some(v) => Ok(v),
    }
}

/// Serialize claims as a pretty JSON array (for `yonk who --json`).
pub fn claims_to_json(claims: &[Claim]) -> String {
    serde_json::to_string_pretty(claims).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::time::Duration;

    fn t(s: &str) -> Target {
        Target::parse(s).unwrap()
    }

    /// A board in a fresh scratch git dir; the dir goes when the guard drops.
    fn temp_board(name: &str) -> (TempDir, Board) {
        let dir = TempDir::new(&format!("claims-{name}"));
        let board = Board::for_git_dir(&dir);
        (dir, board)
    }

    #[test]
    fn parses_targets() {
        assert_eq!(
            t("./src/a.ts::foo"),
            Target {
                path: "src/a.ts".into(),
                symbol: Some("foo".into())
            }
        );
        assert_eq!(t("src\\a.ts").path, "src/a.ts");
        assert_eq!(t("a.rs").symbol, None);
        assert_eq!(t("a.rs::Foo::bar").symbol.as_deref(), Some("Foo::bar"));
        for bad in ["", "::f", "a.rs::", "./"] {
            assert!(Target::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn overlap_rules() {
        let cases = [
            ("a.rs", "a.rs", true),
            ("a.rs", "a.rs::f", true),
            ("a.rs::f", "a.rs", true),
            ("a.rs::f", "a.rs::f", true),
            ("a.rs::f", "a.rs::g", false),
            ("a.rs", "b.rs", false),
            ("a.rs::f", "b.rs::f", false),
            ("./a.rs::f", "a.rs::f", true),
            // One member, as its key and as the source or an older board has it.
            ("a.ts::C.k", "a.ts::C.'k'", true),
            ("a.ts::C[\"k\"]", "a.ts::C.'k'", true),
            ("a.ts::C.\"a-b\"", "a.ts::C.'a-b'", true),
            ("a.ts::C.'j'", "a.ts::C.'k'", false),
            ("a.ts::C.k", "b.ts::C.'k'", false),
            ("a.py::C.k", "a.py::C.'k'", false),
        ];
        for (a, b, want) in cases {
            assert_eq!(t(a).overlaps(&t(b)), want, "{a} vs {b}");
            assert_eq!(t(b).overlaps(&t(a)), want, "{b} vs {a}");
            let held = Claim {
                agent: "a1".into(),
                branch: "b".into(),
                path: t(a).path,
                symbol: t(a).symbol,
                intent: Intent::Replace,
                created_at: 0,
                ttl_secs: 1,
            };
            assert_eq!(held.clashes(&[t(b)], Intent::Replace), want, "{a} vs {b}");
        }
    }

    #[test]
    fn every_spelling_of_a_path_is_one_target() {
        for (s, want) in [
            ("src//a.rs", "src/a.rs"),
            ("src/./a.rs", "src/a.rs"),
            (".//src/a.rs", "src/a.rs"),
            ("././src/a.rs", "src/a.rs"),
            (".\\src\\\\.\\a.rs", "src/a.rs"),
            ("//src/.//a.rs", "/src/a.rs"),
            ("/a.rs", "/a.rs"),
            ("a:/::f", "a:/::f"),
            ("src/", "src/"),
            (".", "."),
            ("a/../b.rs", "a/../b.rs"),
        ] {
            assert_eq!(t(s).to_string(), want, "{s:?}");
            assert_eq!(t(want), t(s), "{want:?} parses back");
        }
        assert!(Target::parse(".//").is_err());

        // Found by tests/property_claims.rs: both agents got `replace`.
        let (_dir, b) = temp_board("spelling");
        let r = b.claim("a1", "m", &[t("src//a.rs")], 9, false, 0).unwrap();
        assert!(r.written);
        let r = b.claim("a2", "m", &[t("src/a.rs")], 9, false, 0).unwrap();
        assert!(!r.written);
        assert_eq!(r.conflicts.len(), 1);
    }

    #[test]
    fn expiry() {
        let c = Claim {
            agent: "a".into(),
            branch: "b".into(),
            path: "x".into(),
            symbol: None,
            intent: Intent::Replace,
            created_at: 100,
            ttl_secs: 50,
        };
        assert!(!c.is_expired(100));
        assert!(!c.is_expired(149));
        assert!(c.is_expired(150));
        let forever = Claim {
            created_at: u64::MAX - 1,
            ttl_secs: u64::MAX,
            ..c
        };
        assert!(!forever.is_expired(u64::MAX - 1));
    }

    #[test]
    fn parses_durations() {
        assert_eq!(parse_duration("90s").unwrap(), 90);
        assert_eq!(parse_duration("30m").unwrap(), 1800);
        assert_eq!(parse_duration("2h").unwrap(), 7200);
        assert_eq!(parse_duration("1d").unwrap(), 86_400);
        assert_eq!(parse_duration("45").unwrap(), 45);
        for bad in ["", "0m", "m", "-5m", "2x", "1.5h", "99999999999999999999d"] {
            assert!(parse_duration(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn who_excludes_expired_and_filters() {
        let (_dir, b) = temp_board("who");
        b.claim("a1", "br1", &[t("a.rs::f")], 100, false, 1000)
            .unwrap();
        b.claim("a2", "br2", &[t("b.rs")], 10, false, 1000).unwrap();
        assert_eq!(b.who(None, 1005).unwrap().len(), 2);
        let live = b.who(None, 1010).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].agent, "a1");
        assert_eq!(b.who(Some(&t("a.rs")), 1005).unwrap().len(), 1);
        assert_eq!(b.who(Some(&t("a.rs::g")), 1005).unwrap().len(), 0);
        assert_eq!(b.who(Some(&t("c.rs")), 1005).unwrap().len(), 0);
    }

    #[test]
    fn conflicts_block_unless_forced() {
        let (_dir, b) = temp_board("conflict");
        let r = b.claim("a1", "m", &[t("a.rs::f")], 100, false, 0).unwrap();
        assert!(r.written && r.conflicts.is_empty());

        // A different symbol in the same file does not conflict.
        let r = b.claim("a2", "m", &[t("a.rs::g")], 100, false, 0).unwrap();
        assert!(r.written && r.conflicts.is_empty());

        // The whole file overlaps both symbols.
        let r = b.claim("a3", "m", &[t("a.rs")], 100, false, 0).unwrap();
        assert!(!r.written);
        assert_eq!(r.conflicts.len(), 2);
        assert_eq!(b.who(None, 0).unwrap().len(), 2);

        let r = b.claim("a3", "m", &[t("a.rs")], 100, true, 0).unwrap();
        assert!(r.written);
        assert_eq!(r.conflicts.len(), 2);
        assert_eq!(b.who(None, 0).unwrap().len(), 3);

        // Own claims never conflict; re-claiming refreshes instead of duplicating.
        let r = b.claim("a1", "m", &[t("a.rs::f")], 100, false, 50).unwrap();
        assert_eq!(r.conflicts.len(), 1); // a3's whole-file claim
        let r = b.claim("a1", "m", &[t("a.rs::f")], 100, true, 50).unwrap();
        assert!(r.written);
        let mine: Vec<_> = b
            .who(None, 50)
            .unwrap()
            .into_iter()
            .filter(|c| c.agent == "a1")
            .collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].created_at, 50);

        // Expired claims don't conflict.
        let r = b.claim("a4", "m", &[t("a.rs")], 100, false, 200).unwrap();
        assert!(r.written && r.conflicts.is_empty());
    }

    #[test]
    fn a_target_given_twice_is_one_claim() {
        // Found by tests/property_claims.rs.
        let (_dir, b) = temp_board("twice");
        let targets = [t("a.rs::g"), t("./a.rs::g"), t("a.rs")];
        b.claim("a1", "m", &targets, 9, false, 0).unwrap();
        let live = b.who(None, 0).unwrap();
        let live: Vec<String> = live.iter().map(|c| c.target().to_string()).collect();
        assert_eq!(live, ["a.rs::g", "a.rs"]);
        assert_eq!(b.release("a1", &[], 0).unwrap(), 2);
    }

    #[test]
    fn release_removes_own_claims_only() {
        let (_dir, b) = temp_board("release");
        b.claim("a1", "m", &[t("a.rs::f"), t("b.rs")], 100, false, 0)
            .unwrap();
        b.claim("a2", "m", &[t("c.rs")], 100, false, 0).unwrap();
        assert_eq!(b.release("a1", &[t("a.rs")], 0).unwrap(), 1);
        assert_eq!(b.release("a1", &[t("c.rs")], 0).unwrap(), 0);
        assert_eq!(b.who(None, 0).unwrap().len(), 2);
        assert_eq!(b.release("a1", &[], 0).unwrap(), 1);
        let left = b.who(None, 0).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].agent, "a2");
    }

    /// Every (held, requested) intent pair: does the request clash?
    const INTENT_PAIRS: [(Intent, Intent, bool); 16] = {
        use Intent::*;
        [
            (Replace, Replace, true),
            (Replace, Extend, true),
            (Replace, Remove, true),
            (Replace, Read, false),
            (Extend, Replace, true),
            (Extend, Extend, false),
            (Extend, Remove, true),
            (Extend, Read, false),
            (Remove, Replace, true),
            (Remove, Extend, true),
            (Remove, Remove, true),
            (Remove, Read, false),
            (Read, Replace, false),
            (Read, Extend, false),
            (Read, Remove, false),
            (Read, Read, false),
        ]
    };

    #[test]
    fn intent_pair_table_covers_every_pair() {
        for a in Intent::ALL {
            for b in Intent::ALL {
                let n = INTENT_PAIRS
                    .iter()
                    .filter(|(x, y, _)| (*x, *y) == (a, b))
                    .count();
                assert_eq!(n, 1, "{a} vs {b} listed {n} times");
            }
        }
    }

    #[test]
    fn intent_clash_rules() {
        for (held, wanted, clash) in INTENT_PAIRS {
            assert_eq!(held.clashes_with(wanted), clash, "{held} vs {wanted}");
            assert_eq!(
                wanted.clashes_with(held),
                clash,
                "symmetric: {wanted} vs {held}"
            );
        }
    }

    #[test]
    fn board_claims_follow_the_intent_table() {
        for (held, wanted, clash) in INTENT_PAIRS {
            let (_dir, b) = temp_board("pairs");
            let r = b
                .claim_with_intent("a1", "m", &[t("a.rs::f")], held, 100, false, 0)
                .unwrap();
            assert!(r.written);
            // Same symbol and the whole file both overlap a1's claim.
            for target in ["a.rs::f", "a.rs"] {
                let r = b
                    .claim_with_intent("a2", "m", &[t(target)], wanted, 100, false, 0)
                    .unwrap();
                assert_eq!(r.written, !clash, "{held} held, {wanted} {target}");
                assert_eq!(r.conflicts.len(), usize::from(clash), "{held} vs {wanted}");
                if clash {
                    assert_eq!(r.conflicts[0].agent, "a1");
                    assert_eq!(r.conflicts[0].intent, held);
                }
                let found = b.clashes("a2", &t(target), wanted, 0).unwrap();
                assert_eq!(found.len(), usize::from(clash), "who: {held} vs {wanted}");
                b.release("a2", &[], 0).unwrap();
            }
            // A different symbol never clashes, whatever the intents.
            let r = b
                .claim_with_intent("a2", "m", &[t("a.rs::g")], wanted, 100, false, 0)
                .unwrap();
            assert!(
                r.written && r.conflicts.is_empty(),
                "{held} vs {wanted} on g"
            );
        }
    }

    #[test]
    fn reclaim_updates_intent_and_own_claims_never_clash() {
        let (_dir, b) = temp_board("reintent");
        b.claim_with_intent("a1", "m", &[t("a.rs")], Intent::Read, 100, false, 0)
            .unwrap();
        let r = b
            .claim_with_intent("a1", "m", &[t("a.rs")], Intent::Remove, 100, false, 1)
            .unwrap();
        assert!(r.written && r.conflicts.is_empty());
        let live = b.who(None, 1).unwrap();
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].intent, Intent::Remove);
        // Now a reader is fine, an extender clashes.
        assert!(b
            .clashes("a2", &t("a.rs"), Intent::Read, 1)
            .unwrap()
            .is_empty());
        assert_eq!(
            b.clashes("a2", &t("a.rs"), Intent::Extend, 1)
                .unwrap()
                .len(),
            1
        );
        assert!(b
            .clashes("a1", &t("a.rs"), Intent::Extend, 1)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn parses_intents() {
        for i in Intent::ALL {
            assert_eq!(Intent::parse(i.as_str()).unwrap(), i);
            assert_eq!(i.as_str().parse::<Intent>().unwrap(), i);
        }
        assert_eq!(Intent::parse(" Extend ").unwrap(), Intent::Extend);
        for bad in ["", "write", "rep", "reads"] {
            assert!(
                matches!(Intent::parse(bad), Err(ClaimError::BadIntent(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn old_claims_without_intent_load_as_replace() {
        let (_dir, b) = temp_board("compat");
        fs::create_dir_all(b.path().parent().unwrap()).unwrap();
        fs::write(
            b.path(),
            r#"{"version":1,"claims":[
                {"agent":"old","branch":"main","path":"a.rs","created_at":0,"ttl_secs":100},
                {"agent":"new","branch":"main","path":"b.rs","intent":"someday","created_at":0,"ttl_secs":100}
            ]}"#,
        )
        .unwrap();
        let live = b.who(None, 0).unwrap();
        assert_eq!(live.len(), 2);
        assert!(live.iter().all(|c| c.intent == Intent::Replace), "{live:?}");
        // An old claim still blocks writers but lets readers through.
        let r = b
            .claim_with_intent("a2", "m", &[t("a.rs")], Intent::Extend, 100, false, 0)
            .unwrap();
        assert!(!r.written);
        let r = b
            .claim_with_intent("a2", "m", &[t("a.rs")], Intent::Read, 100, false, 0)
            .unwrap();
        assert!(r.written);
        // Rewriting the board keeps the old claims loadable, now with an explicit intent.
        let raw = fs::read_to_string(b.path()).unwrap();
        assert!(raw.contains(r#""intent": "replace""#), "{raw}");
        assert!(raw.contains(r#""intent": "read""#), "{raw}");
    }

    #[test]
    fn corrupt_board_is_an_error_not_a_panic() {
        let (_dir, b) = temp_board("corrupt");
        fs::create_dir_all(b.path().parent().unwrap()).unwrap();
        fs::write(b.path(), "{not json").unwrap();
        assert!(matches!(b.who(None, 0), Err(ClaimError::Corrupt { .. })));
        assert!(b.claim("a", "m", &[t("x")], 1, false, 0).is_err());
        // An empty file reads as an empty board.
        fs::write(b.path(), "").unwrap();
        assert!(b.who(None, 0).unwrap().is_empty());
    }

    #[test]
    fn stale_lock_is_broken() {
        let (_dir, b) = temp_board("stale");
        fs::create_dir_all(b.path().parent().unwrap()).unwrap();
        let lock = b.path().with_extension("json.lock");
        let f = File::create(&lock).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(120))
            .unwrap();
        drop(f);
        b.claim("a", "m", &[t("x")], 10, false, 0).unwrap();
        assert!(!lock.exists());
    }

    #[test]
    fn concurrent_claims_leave_a_valid_board() {
        let (_dir, b) = temp_board("concurrent");
        let threads = 16;
        let per_thread = 10;
        std::thread::scope(|s| {
            for i in 0..threads {
                let b = b.clone();
                s.spawn(move || {
                    for j in 0..per_thread {
                        let target = t(&format!("f{i}.rs::s{j}"));
                        let r = b
                            .claim(&format!("agent{i}"), "m", &[target], 3600, false, 0)
                            .unwrap();
                        assert!(r.written);
                    }
                });
            }
        });
        let raw = fs::read_to_string(b.path()).unwrap();
        let parsed: BoardFile = serde_json::from_str(&raw).expect("valid JSON");
        assert_eq!(parsed.claims.len(), threads * per_thread);
        assert!(!b.path().with_extension("json.lock").exists());
        let leftovers = fs::read_dir(b.path().parent().unwrap())
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".tmp.")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_lock_file_left_under_the_os_lock_is_broken_at_once() {
        // The board takes the shared lock (crate::file_lock), OS lock
        // included: a lock file a crashed holder of the OS lock left
        // behind does not block the board until it goes stale.
        let (_dir, b) = temp_board("orphan");
        fs::create_dir_all(b.path().parent().unwrap()).unwrap();
        let lock = b.path().with_extension("json.lock");
        fs::write(
            &lock,
            format!("{}4242 1 0\n", crate::file_lock::UNDER_OS_LOCK),
        )
        .unwrap();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            b.claim("a", "m", &[t("x")], 10, false, 0).unwrap();
            assert!(!lock.exists());
            assert!(b.path().with_extension("json.flock").exists());
        }
    }

    #[test]
    fn lock_timeout_maps_to_the_claim_error() {
        let p = PathBuf::from("/x/claims.json.lock");
        let e = ClaimError::from(LockError::Timeout(p.clone()));
        assert!(matches!(&e, ClaimError::LockTimeout(q) if *q == p));
        assert!(e.to_string().contains("claim board lock"), "{e}");
    }
}
