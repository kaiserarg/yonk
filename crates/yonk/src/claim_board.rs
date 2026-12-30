//! Claim-board plumbing shared by `yonk claim`/`yonk who` (`claims_cmd`) and
//! the `yonk mcp` server (`mcp`): locating the board, resolving the agent id
//! and branch, building sync options and publishing to the remote.
//!
//! Every lookup resolves against the process's working directory, so callers
//! keep their own error wording (CLI flags vs. MCP arguments) on top.

use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use yonk_core::claims::Board;
use yonk_core::claims_sync::{self, SyncOptions};
use yonk_core::file_lock::Lock;

/// Remote used when sync is on and no remote was named.
pub const DEFAULT_REMOTE: &str = "origin";

/// The claim board of the repository containing the working directory.
/// Worktrees of one clone share a board (it lives in the common git dir).
pub fn board() -> Result<Board> {
    let dir = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .or_else(|_| git(&["rev-parse", "--git-common-dir"]))
        .context("not inside a git repository")?;
    Ok(Board::for_git_dir(&PathBuf::from(dir)))
}

/// The agent id: `flag` if non-empty, else `$YONK_AGENT_ID`, else
/// `$YONK_AGENT` (each if non-empty), else [`default_agent_id`].
/// Callers add their own "how to fix it" context to the error.
pub fn agent_id(flag: Option<String>) -> Result<String> {
    if let Some(a) = pick_agent([flag, env_var("YONK_AGENT_ID"), env_var("YONK_AGENT")]) {
        return Ok(a);
    }
    let top = git(&["rev-parse", "--show-toplevel"])?;
    Ok(cwd_default_agent_id(&top))
}

/// [`default_agent_id`] for the worktree `top` of the repository containing the
/// working directory.
pub fn cwd_default_agent_id(top: &str) -> String {
    let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .or_else(|_| git(&["rev-parse", "--git-common-dir"]));
    match common {
        Ok(dir) => default_agent_id(top, Path::new(&dir)),
        Err(_) => top.to_string(),
    }
}

/// The id of an agent nobody named: `<worktree path>#<random id>`. The path
/// tells worktrees apart; the random id, made once per clone and kept in its
/// common git dir, tells apart machines that use the same path (cloud
/// sandboxes). It names no user or host. A repository that can't store one
/// gives the bare path, as older versions did.
pub fn default_agent_id(top: &str, common_dir: &Path) -> String {
    match clone_id(common_dir) {
        Some(id) => format!("{top}#{id}"),
        None => top.to_string(),
    }
}

/// Hex digits in a clone's random id.
const CLONE_ID_LEN: usize = 12;

/// This clone's random id, from `<common>/yonk/clone-id`, made on first use.
/// Racing first uses agree on one.
fn clone_id(common_dir: &Path) -> Option<String> {
    let file = common_dir.join("yonk").join("clone-id");
    let read = || {
        let id = std::fs::read_to_string(&file).ok()?;
        let id = id.trim();
        let valid = id.len() == CLONE_ID_LEN && id.bytes().all(|b| b.is_ascii_hexdigit());
        valid.then(|| id.to_string())
    };
    if let Some(id) = read() {
        return Some(id);
    }
    std::fs::create_dir_all(file.parent()?).ok()?;
    let _lock = Lock::acquire(&file).ok()?;
    if let Some(id) = read() {
        return Some(id);
    }
    // std seeds `RandomState` from the operating system.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH);
    hasher.write_u128(nanos.map_or(0, |d| d.as_nanos()));
    let mut id = format!("{:016x}", hasher.finish());
    id.truncate(CLONE_ID_LEN);
    // Renamed into place, so a reader never sees half an id.
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, format!("{id}\n")).ok()?;
    std::fs::rename(&tmp, &file).ok()?;
    Some(id)
}

/// The agent id named by the environment: `$YONK_AGENT_ID`, else
/// `$YONK_AGENT`; empty values count as unset. One variable names the agent
/// for `yonk claim`, `yonk radar`, `yonk mcp` and the auto-claim hook alike.
pub fn env_agent() -> Option<String> {
    pick_agent([None, env_var("YONK_AGENT_ID"), env_var("YONK_AGENT")])
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The first non-empty candidate, in precedence order: the flag, then
/// `$YONK_AGENT_ID`, then `$YONK_AGENT`.
fn pick_agent(candidates: [Option<String>; 3]) -> Option<String> {
    candidates.into_iter().flatten().find(|a| !a.is_empty())
}

/// The current branch name, or an empty string when it cannot be read.
pub fn current_branch() -> String {
    git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default()
}

/// Sync options for the working directory's clone when `enabled`, using
/// `remote` (trimmed) or [`DEFAULT_REMOTE`] when it is missing or blank.
pub fn sync_options(enabled: bool, remote: Option<&str>) -> Result<Option<SyncOptions>> {
    if !enabled {
        return Ok(None);
    }
    let repo = std::env::current_dir().context("reading the current directory")?;
    Ok(Some(SyncOptions::new(repo, remote_name(remote))))
}

fn remote_name(remote: Option<&str>) -> String {
    remote
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .unwrap_or(DEFAULT_REMOTE)
        .to_string()
}

/// Push this clone's claims (and releases) to the remote. Returns a warning
/// on failure: the local board is already updated and the next sync retries.
pub fn publish(board: &Board, opts: &SyncOptions, now: u64) -> Option<String> {
    claims_sync::sync(board, opts, now).err().map(|e| {
        format!(
            "claims sync with {} failed, kept locally only: {e}",
            opts.remote
        )
    })
}

/// Run git in the working directory and return its trimmed stdout. Stdin is
/// closed so git never waits on the caller's input (the MCP server's stdin
/// is the protocol stream).
pub fn git(args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &str) -> Option<String> {
        Some(v.to_string())
    }

    #[test]
    fn agent_precedence_flag_then_env_and_empty_means_unset() {
        // (flag, $YONK_AGENT_ID, $YONK_AGENT, want)
        type Case = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<&'static str>,
        );
        let cases: &[Case] = &[
            (s("flag"), None, s("env"), Some("flag")),
            (s(""), None, s("env"), Some("env")),
            (None, None, s("env"), Some("env")),
            (None, None, s(""), None),
            (s(""), None, None, None),
            (None, None, None, None),
            (s("flag"), s("id"), s("env"), Some("flag")),
            (None, s("id"), s("env"), Some("id")),
            (None, s("id"), None, Some("id")),
            (s(""), s("id"), s("env"), Some("id")),
            (None, s(""), s("env"), Some("env")),
            (None, s(""), s(""), None),
        ];
        for (flag, id, env, want) in cases {
            assert_eq!(
                pick_agent([flag.clone(), id.clone(), env.clone()]).as_deref(),
                *want,
                "flag={flag:?} id={id:?} env={env:?}"
            );
        }
    }

    #[test]
    fn remote_name_defaults_to_origin_and_trims() {
        let cases: &[(Option<&str>, &str)] = &[
            (None, "origin"),
            (Some(""), "origin"),
            (Some("   "), "origin"),
            (Some("upstream"), "upstream"),
            (Some(" team "), "team"),
        ];
        for (remote, want) in cases {
            assert_eq!(remote_name(*remote), *want, "{remote:?}");
        }
    }

    #[test]
    fn sync_options_only_when_enabled() {
        assert!(sync_options(false, Some("origin")).unwrap().is_none());
        let opts = sync_options(true, None).unwrap().expect("enabled");
        assert_eq!(opts.remote, "origin");
    }

    #[test]
    fn git_failure_is_an_error_not_a_panic() {
        let err = git(&["definitely-not-a-git-subcommand"]).unwrap_err();
        assert!(err
            .to_string()
            .contains("git definitely-not-a-git-subcommand"));
    }
}
